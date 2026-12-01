//! Three small games for a break: Snake, Orbit Run (a maze chase) and Star Drift (a shooter).
//!
//! Only the rules live here. The platform tells a [`Game`] which keys went down and how much time
//! has passed, then draws the [`Shape`]s it hands back. Nothing here reads a clock or a keyboard,
//! so the same seed and the same keys always play out the same way.

use std::collections::VecDeque;
use std::f32::consts::TAU;

/// The games there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Snake,
    Maze,
    Shooter,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Snake, Kind::Maze, Kind::Shooter];

    /// "Snake", "Orbit Run", "Star Drift".
    pub fn name(self) -> &'static str {
        match self {
            Kind::Snake => "Snake",
            Kind::Maze => "Orbit Run",
            Kind::Shooter => "Star Drift",
        }
    }

    /// "snake", "maze", "shooter": the key a best score is saved under.
    pub fn id(self) -> &'static str {
        match self {
            Kind::Snake => "snake",
            Kind::Maze => "maze",
            Kind::Shooter => "shooter",
        }
    }

    /// One short line saying how to play, shown before the first key.
    pub fn how(self) -> &'static str {
        match self {
            Kind::Snake => "Arrows or WASD to turn. Eat the dot, miss yourself.",
            Kind::Maze => "Arrows or WASD to move. Big dots let you eat the squares.",
            Kind::Shooter => "Arrows or A and D to move. Hold Space to fire.",
        }
    }
}

/// A key going down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Fire,
}

/// The keys held down right now, read by the platform each frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub fire: bool,
}

/// Where a game has got to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Laid out and waiting for the first key.
    Ready,
    Playing,
    Paused,
    /// Lost. The platform starts another with [`Game::new`].
    Over,
}

/// How the platform colours a shape. It has greys, from the faintest to the brightest, and one amber.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Dim,
    Wall,
    Soft,
    Body,
    Bright,
    Amber,
}

/// Something to draw, in board units (x right, y down, origin at the board's top left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A filled rounded rectangle. A dot is one with `radius` half its size.
    Rect { x: f32, y: f32, w: f32, h: f32, radius: f32, tone: Tone },
    /// A circle's outline, `thick` wide, centred on (x, y) with outer radius `r`.
    Ring { x: f32, y: f32, r: f32, thick: f32, tone: Tone },
    /// A filled triangle.
    Tri { points: [(f32, f32); 3], tone: Tone },
}

/// A filled circle `size` across, centred on (x, y).
fn dot(x: f32, y: f32, size: f32, tone: Tone) -> Shape {
    block(x, y, size, size, size / 2.0, tone)
}

/// A rounded rectangle centred on (x, y).
fn block(x: f32, y: f32, w: f32, h: f32, radius: f32, tone: Tone) -> Shape {
    Shape::Rect { x: x - w / 2.0, y: y - h / 2.0, w, h, radius, tone }
}

/// How much time one step of the rules covers: short enough that nothing moves far in one, and a
/// fixed length, so a game plays out the same at 60 frames a second as at 300.
const SLICE: f32 = 1.0 / 1024.0;
/// The most time one frame may add, so a stall can't jump anything across the board.
const LONGEST_FRAME: f32 = 0.05;

/// A square on a board, counted from the top left.
type Cell = (i32, i32);

const LEFT: Cell = (-1, 0);
const RIGHT: Cell = (1, 0);
const UP: Cell = (0, -1);
const DOWN: Cell = (0, 1);
const WAYS: [Cell; 4] = [LEFT, RIGHT, UP, DOWN];

fn add(a: Cell, b: Cell) -> Cell {
    (a.0 + b.0, a.1 + b.1)
}

/// The middle of a cell, in board units.
fn centre(cell: Cell) -> (f32, f32) {
    (cell.0 as f32 + 0.5, cell.1 as f32 + 0.5)
}

/// The way an arrow key points.
fn heading(key: Key) -> Option<Cell> {
    match key {
        Key::Left => Some(LEFT),
        Key::Right => Some(RIGHT),
        Key::Up => Some(UP),
        Key::Down => Some(DOWN),
        Key::Fire => None,
    }
}

/// A small, quick random number generator. Games don't need better.
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        // Stirred first, so seeds that are close together still give different games.
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Rng((z ^ (z >> 31)) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 16) % n.max(1) as u64) as usize
    }

    /// From `low` up to, but never reaching, `high`.
    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

/// What every game keeps count of.
struct Tally {
    phase: Phase,
    score: u32,
    lives: u32,
    level: u32,
    rng: Rng,
}

enum Play {
    Snake(Snake),
    Maze(Maze),
    Shooter(Shooter),
}

/// One game being played.
pub struct Game {
    kind: Kind,
    tally: Tally,
    /// Time handed over by the platform that was too short to make another step of the rules.
    spare: f32,
    play: Play,
}

impl Game {
    /// A new game, laid out and waiting (`Phase::Ready`). Nothing moves until a key is pressed.
    pub fn new(kind: Kind, seed: u64) -> Game {
        let mut rng = Rng::new(seed);
        let play = match kind {
            Kind::Snake => Play::Snake(Snake::new(&mut rng)),
            Kind::Maze => Play::Maze(Maze::new()),
            Kind::Shooter => Play::Shooter(Shooter::new(&mut rng)),
        };
        let lives = if kind == Kind::Snake { 1 } else { 3 };
        Game { kind, tally: Tally { phase: Phase::Ready, score: 0, lives, level: 1, rng }, spare: 0.0, play }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn phase(&self) -> Phase {
        self.tally.phase
    }

    pub fn score(&self) -> u32 {
        self.tally.score
    }

    /// Lives left, for the games that have them (Maze and Shooter: 3 to start; Snake: always 1).
    pub fn lives(&self) -> u32 {
        self.tally.lives
    }

    /// The level or wave being played, from 1.
    pub fn level(&self) -> u32 {
        self.tally.level
    }

    /// The board's size in units, which never changes for a game.
    pub fn board(&self) -> (f32, f32) {
        match self.kind {
            Kind::Snake => (SNAKE_W as f32, SNAKE_H as f32),
            Kind::Maze => (MAZE_W as f32, MAZE_H as f32),
            Kind::Shooter => (SKY_W, SKY_H),
        }
    }

    /// A key going down. In `Ready` the first press starts the game (and counts as that key).
    /// In `Over` or `Paused` it does nothing: the platform restarts with `Game::new` and resumes
    /// with `toggle_pause`.
    pub fn press(&mut self, key: Key) {
        let first = self.tally.phase == Phase::Ready;
        if first {
            self.tally.phase = Phase::Playing;
        } else if self.tally.phase != Phase::Playing {
            return;
        }
        match &mut self.play {
            Play::Snake(snake) => snake.press(key, first),
            Play::Maze(maze) => maze.press(key),
            Play::Shooter(shooter) => shooter.press(key),
        }
    }

    /// Pauses a game being played, or carries on a paused one. Nothing in `Ready` or `Over`.
    pub fn toggle_pause(&mut self) {
        self.tally.phase = match self.tally.phase {
            Phase::Playing => Phase::Paused,
            Phase::Paused => Phase::Playing,
            other => other,
        };
    }

    /// Pauses a game being played (the launcher lost focus or a menu opened). Nothing otherwise.
    pub fn pause(&mut self) {
        if self.tally.phase == Phase::Playing {
            self.tally.phase = Phase::Paused;
        }
    }

    /// Moves the game on by `seconds`, the time since the last frame. Only does anything while
    /// `Playing`. No more than a twentieth of a second counts, so a stall can't jump anything.
    pub fn advance(&mut self, seconds: f32, held: Held) {
        if self.tally.phase != Phase::Playing {
            return;
        }
        // Written this way round so that a time that isn't a number counts as none.
        self.spare += if seconds > 0.0 { seconds.min(LONGEST_FRAME) } else { 0.0 };
        while self.spare >= SLICE && self.tally.phase == Phase::Playing {
            self.spare -= SLICE;
            match &mut self.play {
                Play::Snake(snake) => snake.step(&mut self.tally, SLICE),
                Play::Maze(maze) => maze.step(&mut self.tally, SLICE, held),
                Play::Shooter(shooter) => shooter.step(&mut self.tally, SLICE, held),
            }
        }
        if self.tally.phase == Phase::Over {
            self.spare = 0.0;
        }
    }

    /// Clears `out` and fills it with what to draw, back to front. Everything is drawn where it
    /// has got to this instant, the spare time included, so movement is even at any frame rate.
    pub fn shapes(&self, out: &mut Vec<Shape>) {
        out.clear();
        match &self.play {
            Play::Snake(snake) => snake.shapes(self.spare, out),
            Play::Maze(maze) => maze.shapes(self.tally.level, self.spare, out),
            Play::Shooter(shooter) => shooter.shapes(self.tally.level, self.spare, out),
        }
    }
}

// Snake

const SNAKE_W: i32 = 32;
const SNAKE_H: i32 = 16;
/// How thick the snake is drawn, in cells, and how round its ends and corners are.
const SNAKE_THICK: f32 = 0.8;
const SNAKE_ROUND: f32 = 0.3;
/// Seconds a step takes at the start, and the least it shortens to.
const SNAKE_SLOWEST: f32 = 0.11;
const SNAKE_FASTEST: f32 = 0.06;

/// The cell itself, or the one it comes back in at after leaving by an edge.
fn wrap(cell: Cell) -> Cell {
    (cell.0.rem_euclid(SNAKE_W), cell.1.rem_euclid(SNAKE_H))
}

struct Snake {
    /// The cells it lies on, tail first.
    cells: VecDeque<Cell>,
    /// The way the head is sliding.
    dir: Cell,
    /// Turns asked for and not yet made, the next one first.
    turns: [Option<Cell>; 2],
    dot: Cell,
    /// Seconds a step from one cell to the next takes, and how far into this one it is.
    step: f32,
    timer: f32,
    /// It has just eaten, so the tail stays where it is for this step.
    growing: bool,
}

impl Snake {
    fn new(rng: &mut Rng) -> Snake {
        let mut cells = VecDeque::with_capacity((SNAKE_W * SNAKE_H) as usize);
        cells.extend((14..18).map(|x| (x, SNAKE_H / 2)));
        let mut snake =
            Snake { cells, dir: RIGHT, turns: [None; 2], dot: (0, 0), step: SNAKE_SLOWEST, timer: 0.0, growing: false };
        snake.place_dot(rng);
        snake
    }

    /// `first` is the press that starts the game: the head hasn't set off, so it turns at once.
    fn press(&mut self, key: Key, first: bool) {
        let Some(turn) = heading(key) else { return };
        let last = self.turns[1].or(self.turns[0]).unwrap_or(self.dir);
        // The same way again is no turn, and straight back would run into its own neck.
        if turn == last || turn == (-last.0, -last.1) {
            return;
        }
        if first {
            self.dir = turn;
        } else if let Some(slot) = self.turns.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(turn);
        }
    }

    /// Puts the dot on a cell the snake isn't on. False when there is none left.
    fn place_dot(&mut self, rng: &mut Rng) -> bool {
        let free = ((SNAKE_W * SNAKE_H) as usize).saturating_sub(self.cells.len());
        let mut skip = rng.below(free);
        for y in 0..SNAKE_H {
            for x in 0..SNAKE_W {
                if self.cells.contains(&(x, y)) {
                    continue;
                }
                if skip == 0 {
                    self.dot = (x, y);
                    return true;
                }
                skip -= 1;
            }
        }
        false
    }

    fn step(&mut self, tally: &mut Tally, seconds: f32) {
        self.timer += seconds;
        if self.timer < self.step {
            return;
        }
        // The head has reached the next cell, and the tail has left its own unless it is growing.
        self.timer -= self.step;
        let head = wrap(add(self.cells[self.cells.len() - 1], self.dir));
        self.cells.push_back(head);
        if !self.growing {
            self.cells.pop_front();
        }
        self.growing = head == self.dot;
        if self.growing {
            tally.score += 1;
            self.step = (self.step * 0.98).max(SNAKE_FASTEST);
            if !self.place_dot(&mut tally.rng) {
                // It fills the whole board. There is nowhere left to go.
                tally.phase = Phase::Over;
            }
        }
        if let Some(turn) = self.turns[0] {
            self.dir = turn;
            self.turns = [self.turns[1], None];
        }
        // The game ends as the head sets off into its own body, before the two overlap. The tail's
        // cell is safe, because the tail moves out as the head moves in, unless it is growing.
        let ahead = wrap(add(head, self.dir));
        if self.cells.iter().skip(usize::from(!self.growing)).any(|&cell| cell == ahead) {
            tally.phase = Phase::Over;
            self.timer = 0.0;
        }
    }

    fn shapes(&self, ahead: f32, out: &mut Vec<Shape>) {
        let slide = ((self.timer + ahead) / self.step).clamp(0.0, 1.0);
        let (x, y) = centre(self.dot);
        out.push(dot(x, y, 0.5, Tone::Amber));
        let last = self.cells.len() - 1;
        for i in 0..last {
            let from = if i == 0 && !self.growing { slide } else { 0.0 };
            snake_bar(out, self.cells[i], self.cells[i + 1], from, 1.0, Tone::Body);
        }
        let (head, next) = (self.cells[last], wrap(add(self.cells[last], self.dir)));
        snake_bar(out, head, next, 0.0, slide, Tone::Body);
        snake_bar(out, head, next, slide, slide, Tone::Bright);
    }
}

/// Draws part of the snake's line from cell `a` to the next cell `b`: the stretch between `from`
/// and `to`, each a share of the way from 0 to 1. When `b` is across an edge the line is drawn
/// twice, leaving by one edge and coming in at the other, never as a bar across the board.
fn snake_bar(out: &mut Vec<Shape>, a: Cell, b: Cell, from: f32, to: f32, tone: Tone) {
    // A gap of more than one cell means the step went round an edge, the other way.
    let one = |gap: i32| if gap.abs() > 1 { -gap.signum() } else { gap };
    let way = (one(b.0 - a.0), one(b.1 - a.1));
    let round = (b.0 - a.0 - way.0, b.1 - a.1 - way.1);
    let (x, y) = centre(a);
    let (x0, y0) = (x + way.0 as f32 * from, y + way.1 as f32 * from);
    let (x1, y1) = (x + way.0 as f32 * to, y + way.1 as f32 * to);
    for shift in [(0, 0), round].into_iter().take(if round == (0, 0) { 1 } else { 2 }) {
        out.push(Shape::Rect {
            x: x0.min(x1) - SNAKE_THICK / 2.0 + shift.0 as f32,
            y: y0.min(y1) - SNAKE_THICK / 2.0 + shift.1 as f32,
            w: (x1 - x0).abs() + SNAKE_THICK,
            h: (y1 - y0).abs() + SNAKE_THICK,
            radius: SNAKE_ROUND,
            tone,
        });
    }
}

// Orbit Run

/// The maze. `#` is wall, `.` a dot, `o` a big dot that turns the chase round, `P` where the player
/// starts and `1` to `3` where the chasers do (with a dot under each). Every wall inside the
/// border is a short bar standing on its own, so there are no dead ends and many ways round.
const MAZE: [&str; MAZE_H as usize] = [
    "###############################",
    "#..............3..............#",
    "#.#####.#.###.###.###.#.#####.#",
    "#..o....#..1.......2..#....o..#",
    "#.#.###.#.#.#######.#.#.###.#.#",
    "#.#.......#.........#.......#.#",
    "#.#.#####.#.#.###.#.#.#####.#.#",
    "#...........#.....#...........#",
    "#.#.#####.#.#.###.#.#.#####.#.#",
    "#.#.......#.........#.......#.#",
    "#.#.###.#.#.#######.#.#.###.#.#",
    "#..o....#......P......#....o..#",
    "#.#####.#.###.###.###.#.#####.#",
    "#.............................#",
    "###############################",
];
const MAZE_W: i32 = 31;
const MAZE_H: i32 = 15;
/// Cells a second.
const PLAYER_SPEED: f32 = 7.0;
/// How long a big dot lets the player eat the chasers for.
const HUNT_SECONDS: f32 = 6.0;
/// How long before that ends the chasers start to flicker, to say so.
const HUNT_WARNING: f32 = 1.5;
/// How long a chaser that was eaten stays away.
const AWAY_SECONDS: f32 = 3.0;
/// How fast a chaser runs away, next to the player.
const WEAK_PACE: f32 = 0.55;
/// How thick the walls are, in cells. Thin, so the ways between them read as the open part.
const WALL_THICK: f32 = 0.3;
/// How close the middles of the player and a chaser come, in cells, before it counts as a touch.
const TOUCH: f32 = 0.6;

/// What the map has at a cell. `None` off the board.
fn maze_at(cell: Cell) -> Option<u8> {
    let row = MAZE.get(usize::try_from(cell.1).ok()?)?;
    row.as_bytes().get(usize::try_from(cell.0).ok()?).copied()
}

/// Whether a cell can be walked on.
fn open(cell: Cell) -> bool {
    maze_at(cell).is_some_and(|mark| mark != b'#')
}

/// The cell the map marks with this letter.
fn marked(mark: u8) -> Cell {
    for (y, row) in MAZE.iter().enumerate() {
        if let Some(x) = row.bytes().position(|byte| byte == mark) {
            return (x as i32, y as i32);
        }
    }
    (1, 1)
}

/// How fast the chasers are next to the player: four fifths at first, a little more each level.
fn chaser_pace(level: u32) -> f32 {
    (0.8 + 0.06 * level.saturating_sub(1) as f32).min(1.05)
}

/// The walls as shapes: each run of wall cells along a row or down a column is one long, thin bar.
fn maze_walls() -> Vec<Shape> {
    let wall = |cell: Cell| maze_at(cell) == Some(b'#');
    let bar = |a: Cell, b: Cell| Shape::Rect {
        x: a.0 as f32 + (1.0 - WALL_THICK) / 2.0,
        y: a.1 as f32 + (1.0 - WALL_THICK) / 2.0,
        w: (b.0 - a.0) as f32 + WALL_THICK,
        h: (b.1 - a.1) as f32 + WALL_THICK,
        radius: WALL_THICK / 2.0,
        tone: Tone::Wall,
    };
    let mut walls = Vec::new();
    for (way, lines, length) in [(RIGHT, MAZE_H, MAZE_W), (DOWN, MAZE_W, MAZE_H)] {
        for line in 0..lines {
            let mut at = 0;
            while at < length {
                let start = if way == RIGHT { (at, line) } else { (line, at) };
                let mut end = start;
                while wall(start) && wall(add(end, way)) {
                    end = add(end, way);
                    at += 1;
                }
                // A wall cell with no wall on any side is a post, drawn once, with the rows.
                let alone = way == RIGHT && wall(start) && !WAYS.iter().any(|&side| wall(add(start, side)));
                if end != start || alone {
                    walls.push(bar(start, end));
                }
                at += 1;
            }
        }
    }
    walls
}

/// Something that walks the maze a cell at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Walker {
    from: Cell,
    /// The cell it is walking to. The same as `from` while it stands still.
    to: Cell,
    /// How much of the way from one to the other it has covered, from 0 to 1.
    along: f32,
}

impl Walker {
    fn at(cell: Cell) -> Walker {
        Walker { from: cell, to: cell, along: 0.0 }
    }

    fn resting(&self) -> bool {
        self.from == self.to
    }

    fn way(&self) -> Cell {
        (self.to.0 - self.from.0, self.to.1 - self.from.1)
    }

    /// Where its middle is, `extra` of a cell further on but never past the cell it is going to.
    fn place(&self, extra: f32) -> (f32, f32) {
        let along = if self.resting() { 0.0 } else { (self.along + extra).min(1.0) };
        let ((x0, y0), (x1, y1)) = (centre(self.from), centre(self.to));
        (x0 + (x1 - x0) * along, y0 + (y1 - y0) * along)
    }
}

/// One of the squares that chase the player.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chaser {
    walker: Walker,
    /// Where it starts, and comes back to after it is eaten.
    home: Cell,
    /// It runs from the player and can be eaten, until the hunt is over.
    weak: bool,
    /// Seconds until it comes back after being eaten. Until then it isn't on the board.
    away: f32,
}

impl Chaser {
    fn at(home: Cell) -> Chaser {
        Chaser { walker: Walker::at(home), home, weak: false, away: 0.0 }
    }

    fn here(&self) -> bool {
        self.away <= 0.0
    }
}

struct Maze {
    walls: Vec<Shape>,
    /// What lies on each cell, row by row: 0 nothing, 1 a dot, 2 a big dot.
    dots: Vec<u8>,
    dots_left: u32,
    player: Walker,
    /// The way the player last asked to go, taken at the next cell where it is open.
    want: Option<Cell>,
    chasers: Vec<Chaser>,
    /// Seconds left of a hunt, in which the player eats the chasers that were there as it began.
    hunt: f32,
    /// How many chasers this hunt has eaten. Each is worth twice the one before.
    eaten: u32,
    /// Seconds for which nothing moves: after a touch, and as a level starts.
    rest: f32,
    /// The player was touched, so everyone goes back to their starts when the rest is over.
    caught: bool,
}

impl Maze {
    fn new() -> Maze {
        let mut maze = Maze {
            walls: maze_walls(),
            dots: Vec::new(),
            dots_left: 0,
            player: Walker::at(marked(b'P')),
            want: None,
            chasers: Vec::with_capacity(3),
            hunt: 0.0,
            eaten: 0,
            rest: 0.0,
            caught: false,
        };
        maze.lay_dots();
        maze.send_home(1);
        maze
    }

    fn lay_dots(&mut self) {
        self.dots.clear();
        self.dots.extend(MAZE.iter().flat_map(|row| row.bytes()).map(|mark| match mark {
            b'.' | b'1'..=b'3' => 1,
            b'o' => 2,
            _ => 0,
        }));
        self.dots_left = self.dots.iter().filter(|&&dot| dot != 0).count() as u32;
    }

    /// Puts the player and the chasers back where they start. There are three chasers from level 3.
    fn send_home(&mut self, level: u32) {
        self.player = Walker::at(marked(b'P'));
        self.hunt = 0.0;
        self.chasers.clear();
        self.chasers.extend(b"123".iter().take(if level >= 3 { 3 } else { 2 }).map(|&mark| Chaser::at(marked(mark))));
    }

    fn press(&mut self, key: Key) {
        if let Some(way) = heading(key) {
            self.want = Some(way);
        }
    }

    fn step(&mut self, tally: &mut Tally, seconds: f32, held: Held) {
        if self.rest > 0.0 {
            self.rest -= seconds;
            if self.rest <= 0.0 && self.caught {
                self.caught = false;
                self.send_home(tally.level);
            }
            return;
        }
        // A key held down counts once the last turn asked for has been made or can't be: so
        // holding one key and tapping another makes the tapped turn, then carries on as held.
        // While it is moving only a turn to the side counts, or two opposite keys held together
        // would have it turning back and forth on the spot.
        let (going, resting, from) = (self.player.way(), self.player.resting(), self.player.from);
        if self.want.is_none_or(|want| want == going || resting) {
            let ways = [(held.left, LEFT), (held.right, RIGHT), (held.up, UP), (held.down, DOWN)];
            let fits = |way: Cell| if resting { open(add(from, way)) } else { way.0 * going.0 + way.1 * going.1 == 0 };
            if let Some(&(_, way)) = ways.iter().find(|&&(down, way)| down && fits(way)) {
                self.want = Some(way);
            }
        }
        self.walk_player(tally, PLAYER_SPEED * seconds);
        if self.rest > 0.0 {
            return;
        }
        if self.hunt > 0.0 {
            self.hunt -= seconds;
            if self.hunt <= 0.0 {
                self.chasers.iter_mut().for_each(|chaser| chaser.weak = false);
            }
        }
        let (pace, weak_pace) = (PLAYER_SPEED * chaser_pace(tally.level) * seconds, PLAYER_SPEED * WEAK_PACE * seconds);
        let ((x, y), target) = (self.player.place(0.0), self.player.to);
        let mut touched = false;
        for chaser in &mut self.chasers {
            if !chaser.here() {
                chaser.away -= seconds;
                // It comes back where it started, but waits rather than land on the player.
                if chaser.here() && (chaser.home.0 - target.0).abs() + (chaser.home.1 - target.1).abs() < 4 {
                    chaser.away = 0.25;
                }
                continue;
            }
            walk_chaser(&mut chaser.walker, target, if chaser.weak { weak_pace } else { pace }, chaser.weak, &mut tally.rng);
            let (cx, cy) = chaser.walker.place(0.0);
            if (cx - x).abs() + (cy - y).abs() >= TOUCH {
                continue;
            }
            if chaser.weak {
                // Eaten: ten for the first of a hunt, then twenty, then forty.
                tally.score += 10 << self.eaten.min(2);
                self.eaten += 1;
                *chaser = Chaser { away: AWAY_SECONDS, ..Chaser::at(chaser.home) };
            } else {
                touched = true;
            }
        }
        if touched {
            tally.lives = tally.lives.saturating_sub(1);
            if tally.lives == 0 {
                tally.phase = Phase::Over;
            } else {
                (self.rest, self.caught, self.want) = (1.0, true, None);
            }
        }
    }

    /// The way to leave `here` by: the way asked for if it is open, or else straight on.
    fn way_from(&self, here: Cell, going: Option<Cell>) -> Option<Cell> {
        [self.want, going].into_iter().flatten().find(|&way| open(add(here, way)))
    }

    fn walk_player(&mut self, tally: &mut Tally, distance: f32) {
        // Turning straight back needn't wait for the next cell.
        if !self.player.resting() && self.want == Some((-self.player.way().0, -self.player.way().1)) {
            self.player = Walker { from: self.player.to, to: self.player.from, along: 1.0 - self.player.along };
        }
        if self.player.resting() {
            let Some(way) = self.way_from(self.player.from, None) else { return };
            self.player.to = add(self.player.from, way);
        }
        self.player.along += distance;
        if self.player.along < 1.0 {
            return;
        }
        // It has reached a cell: take what lies there, then pick the way on.
        let here = self.player.to;
        match std::mem::take(&mut self.dots[(here.1 * MAZE_W + here.0) as usize]) {
            0 => {}
            dot => {
                tally.score += if dot == 2 { 5 } else { 1 };
                self.dots_left -= 1;
                if dot == 2 {
                    // The chase turns round: every chaser on the board runs, and can be eaten.
                    (self.hunt, self.eaten) = (HUNT_SECONDS, 0);
                    for chaser in self.chasers.iter_mut().filter(|chaser| chaser.here()) {
                        chaser.weak = true;
                        let walker = chaser.walker;
                        if !walker.resting() {
                            chaser.walker = Walker { from: walker.to, to: walker.from, along: 1.0 - walker.along };
                        }
                    }
                }
            }
        }
        if self.dots_left == 0 {
            tally.level += 1;
            tally.score += 20;
            self.lay_dots();
            self.send_home(tally.level);
            (self.rest, self.want) = (1.0, None);
            return;
        }
        self.player = match self.way_from(here, Some(self.player.way())) {
            Some(way) => Walker { from: here, to: add(here, way), along: self.player.along - 1.0 },
            None => Walker::at(here),
        };
    }

    fn shapes(&self, level: u32, ahead: f32, out: &mut Vec<Shape>) {
        out.extend_from_slice(&self.walls);
        for (i, &kind) in self.dots.iter().enumerate() {
            let (x, y) = centre((i as i32 % MAZE_W, i as i32 / MAZE_W));
            match kind {
                0 => {}
                1 => out.push(dot(x, y, 0.2, Tone::Soft)),
                _ => out.push(dot(x, y, 0.5, Tone::Bright)),
            }
        }
        // Nothing is drawn ahead of where it is while it is being held still.
        let ahead = if self.rest > 0.0 { 0.0 } else { ahead * PLAYER_SPEED };
        // As a hunt runs out, what it changed flickers back to how it was, five times a second.
        let hunting = self.hunt > 0.0 && (self.hunt > HUNT_WARNING || (self.hunt * 10.0) as u32 % 2 == 1);
        for chaser in self.chasers.iter().filter(|chaser| chaser.here()) {
            let walker = chaser.walker;
            let (x, y) = walker.place(ahead * if chaser.weak { WEAK_PACE } else { chaser_pace(level) });
            if chaser.weak && hunting {
                // Hollow: there for the taking.
                hollow(out, x, y, 0.72, 0.16, Tone::Body);
            } else {
                // The brightest thing on the board, with an eye that looks where it is going.
                let way = walker.way();
                out.push(block(x, y, 0.72, 0.72, 0.2, Tone::Bright));
                out.push(block(x + way.0 as f32 * 0.14, y + way.1 as f32 * 0.14, 0.26, 0.26, 0.08, Tone::Dim));
            }
        }
        // The player is a ring, and fills in for as long as it can eat.
        let (x, y) = self.player.place(ahead);
        out.push(if hunting { dot(x, y, 0.8, Tone::Amber) } else { Shape::Ring { x, y, r: 0.4, thick: 0.15, tone: Tone::Amber } });
    }
}

/// A square's outline, `size` across and `thick` wide, centred on (x, y).
fn hollow(out: &mut Vec<Shape>, x: f32, y: f32, size: f32, thick: f32, tone: Tone) {
    let (edge, inner) = ((size - thick) / 2.0, size - thick * 2.0);
    out.push(block(x, y - edge, size, thick, 0.0, tone));
    out.push(block(x, y + edge, size, thick, 0.0, tone));
    out.push(block(x - edge, y, thick, inner, 0.0, tone));
    out.push(block(x + edge, y, thick, inner, 0.0, tone));
}

/// Moves a chaser on. At each cell it takes the open way that ends nearest the cell the player
/// is heading for, or furthest from it when it is running away, never straight back unless there
/// is no other way, and at one junction in five it takes a way at random, so chasers don't end up
/// stacked on each other.
fn walk_chaser(chaser: &mut Walker, target: Cell, distance: f32, flee: bool, rng: &mut Rng) {
    if !chaser.resting() {
        chaser.along += distance;
        if chaser.along < 1.0 {
            return;
        }
        chaser.along -= 1.0;
    }
    let here = chaser.to;
    let back = (chaser.from.0 - here.0, chaser.from.1 - here.1);
    let mut ways = [back; 4];
    let mut count = 0;
    for way in WAYS {
        if way != back && open(add(here, way)) {
            ways[count] = way;
            count += 1;
        }
    }
    let far = |way: &Cell| (here.0 + way.0 - target.0).pow(2) + (here.1 + way.1 - target.1).pow(2);
    let way = match count {
        0 | 1 => ways[0],
        _ if rng.below(5) == 0 => ways[rng.below(count)],
        _ if flee => ways[..count].iter().copied().max_by_key(far).unwrap_or(back),
        _ => ways[..count].iter().copied().min_by_key(far).unwrap_or(back),
    };
    *chaser = Walker { from: here, to: add(here, way), along: chaser.along };
}

// Star Drift

const SKY_W: f32 = 32.0;
const SKY_H: f32 = 16.0;
/// How high the ship's nose is. An enemy that gets down this far has landed.
const SHIP_NOSE: f32 = 14.2;
/// Half the ship's width, and its height.
const SHIP_HALF: f32 = 0.7;
const SHIP_TALL: f32 = 1.1;
/// Units a second.
const SHIP_SPEED: f32 = 18.0;
const SHOT_SPEED: f32 = 26.0;
const SHOT_EVERY: f32 = 0.22;
const SHOT_W: f32 = 0.14;
const SHOT_H: f32 = 0.6;
const STARS: usize = 28;
/// How many enemies come in together.
const GROUP: u32 = 3;

/// How many enemies a wave has: six, and two more each level up to sixteen.
fn wave_size(level: u32) -> u32 {
    4 + 2 * level.clamp(1, 6)
}

/// How fast enemies come down, in units a second: 8% faster each level.
fn drift(level: u32) -> f32 {
    1.1 * 1.08f32.powi(level.saturating_sub(1).min(200) as i32)
}

/// Seconds between one group of enemies coming in and the next, a little shorter each level.
fn group_gap(level: u32) -> f32 {
    (2.1 - 0.1 * level as f32).max(1.0)
}

struct Enemy {
    /// The line it sways about, how far it sways to each side and how quickly.
    home: f32,
    reach: f32,
    swing: f32,
    /// How far round its sway it is, as an angle.
    turn: f32,
    y: f32,
    hits_left: u8,
    /// It takes two shots, and is drawn a little larger.
    tough: bool,
}

impl Enemy {
    fn size(&self) -> (f32, f32) {
        if self.tough { (1.5, 1.1) } else { (1.2, 0.9) }
    }

    /// Where its middle is across the board, `ahead` seconds from now.
    fn x(&self, ahead: f32) -> f32 {
        self.home + self.reach * (self.turn + self.swing * ahead).sin()
    }
}

struct Star {
    x: f32,
    y: f32,
    speed: f32,
}

struct Shooter {
    /// The middle of the ship, and how fast it is moving (to the right is positive).
    ship: f32,
    ship_speed: f32,
    /// The middle of each shot.
    shots: Vec<(f32, f32)>,
    /// Seconds until it can fire again.
    reload: f32,
    enemies: Vec<Enemy>,
    /// How many of this wave's enemies have yet to come in, and how many have.
    to_come: u32,
    entered: u32,
    /// Seconds until the next group comes in.
    next_group: f32,
    /// Seconds until the next wave starts, once this one is cleared.
    rest: f32,
    stars: Vec<Star>,
}

impl Shooter {
    fn new(rng: &mut Rng) -> Shooter {
        let star = |rng: &mut Rng| Star { x: rng.between(0.0, SKY_W), y: rng.between(0.0, SKY_H), speed: rng.between(0.25, 0.9) };
        Shooter {
            ship: SKY_W / 2.0,
            ship_speed: 0.0,
            shots: Vec::with_capacity(8),
            reload: 0.0,
            enemies: Vec::with_capacity(16),
            to_come: wave_size(1),
            entered: 0,
            next_group: 0.0,
            rest: 0.0,
            stars: (0..STARS).map(|_| star(rng)).collect(),
        }
    }

    fn press(&mut self, key: Key) {
        if key == Key::Fire {
            self.fire();
        }
    }

    fn fire(&mut self) {
        if self.reload <= 0.0 {
            self.shots.push((self.ship, SHIP_NOSE - SHOT_H / 2.0));
            self.reload = SHOT_EVERY;
        }
    }

    /// Brings in the next few enemies along the top, spread across the board.
    fn enter_group(&mut self, tally: &mut Tally) {
        let group = self.to_come.min(GROUP);
        let lane = SKY_W / group as f32;
        for place in 0..group {
            // From level 3, every fourth enemy of a wave takes two shots.
            let tough = tally.level >= 3 && self.entered % 4 == 3;
            let reach = tally.rng.between(1.2, 2.8);
            let home = lane * (place as f32 + tally.rng.between(0.25, 0.75));
            self.enemies.push(Enemy {
                home: home.clamp(reach + 1.0, SKY_W - reach - 1.0),
                reach,
                swing: tally.rng.between(0.9, 1.6),
                turn: tally.rng.between(0.0, TAU),
                y: -0.4,
                hits_left: if tough { 2 } else { 1 },
                tough,
            });
            self.entered += 1;
        }
        self.to_come -= group;
    }

    fn step(&mut self, tally: &mut Tally, seconds: f32, held: Held) {
        for star in &mut self.stars {
            star.y += star.speed * seconds;
            if star.y > SKY_H {
                (star.x, star.y) = (tally.rng.between(0.0, SKY_W), star.y - SKY_H);
            }
        }
        self.ship_speed = SHIP_SPEED * (f32::from(held.right) - f32::from(held.left));
        self.ship = (self.ship + self.ship_speed * seconds).clamp(SHIP_HALF, SKY_W - SHIP_HALF);
        self.reload = (self.reload - seconds).max(0.0);
        if held.fire {
            self.fire();
        }
        for shot in &mut self.shots {
            shot.1 -= SHOT_SPEED * seconds;
        }
        self.shots.retain(|shot| shot.1 > -SHOT_H / 2.0);

        if self.rest > 0.0 {
            self.rest -= seconds;
            if self.rest <= 0.0 {
                tally.level += 1;
                (self.to_come, self.entered, self.next_group) = (wave_size(tally.level), 0, 0.0);
            }
        } else if self.to_come > 0 {
            self.next_group -= seconds;
            if self.next_group <= 0.0 {
                self.enter_group(tally);
                self.next_group = group_gap(tally.level);
            }
        }

        let fall = drift(tally.level) * seconds;
        let (shots, mut landed) = (&mut self.shots, 0);
        self.enemies.retain_mut(|enemy| {
            enemy.y += fall;
            enemy.turn = (enemy.turn + enemy.swing * seconds) % TAU;
            let ((w, h), x) = (enemy.size(), enemy.x(0.0));
            let hit = |&(sx, sy): &(f32, f32)| (sx - x).abs() < (w + SHOT_W) / 2.0 && (sy - enemy.y).abs() < (h + SHOT_H) / 2.0;
            if let Some(shot) = shots.iter().position(hit) {
                shots.swap_remove(shot);
                enemy.hits_left = enemy.hits_left.saturating_sub(1);
                if enemy.hits_left == 0 {
                    tally.score += 1;
                    return false;
                }
            }
            // Down at the ship's row it has landed, whether or not the ship was under it.
            if enemy.y + h / 2.0 >= SHIP_NOSE {
                landed += 1;
                return false;
            }
            true
        });
        tally.lives = tally.lives.saturating_sub(landed);
        if tally.lives == 0 {
            tally.phase = Phase::Over;
        } else if self.enemies.is_empty() && self.to_come == 0 && self.rest <= 0.0 {
            self.rest = 1.0;
        }
    }

    fn shapes(&self, level: u32, ahead: f32, out: &mut Vec<Shape>) {
        for star in &self.stars {
            out.push(dot(star.x, star.y + star.speed * ahead, 0.08, Tone::Dim));
        }
        for enemy in &self.enemies {
            let (w, h) = enemy.size();
            let tone = if enemy.hits_left > 1 { Tone::Wall } else { Tone::Body };
            out.push(block(enemy.x(ahead), enemy.y + drift(level) * ahead, w, h, 0.28, tone));
        }
        for &(x, y) in &self.shots {
            out.push(block(x, y - SHOT_SPEED * ahead, SHOT_W, SHOT_H, SHOT_W / 2.0, Tone::Amber));
        }
        let x = (self.ship + self.ship_speed * ahead).clamp(SHIP_HALF, SKY_W - SHIP_HALF);
        let base = SHIP_NOSE + SHIP_TALL;
        out.push(Shape::Tri { points: [(x, SHIP_NOSE), (x - SHIP_HALF, base), (x + SHIP_HALF, base)], tone: Tone::Bright });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Held = Held { left: false, right: false, up: false, down: false, fire: false };
    const FIRE: Held = Held { fire: true, ..NONE };

    fn shapes(game: &Game) -> Vec<Shape> {
        let mut out = Vec::new();
        game.shapes(&mut out);
        out
    }

    /// Plays `seconds` of the game at `fps` frames a second.
    fn run(game: &mut Game, seconds: f32, fps: u32, held: Held) {
        for _ in 0..(seconds * fps as f32).round() as u32 {
            game.advance(1.0 / fps as f32, held);
        }
    }

    /// A shape's numbers and tone, for comparing, and the box it fits in.
    fn numbers(shape: &Shape) -> ([f32; 6], Tone, [f32; 4]) {
        match *shape {
            Shape::Rect { x, y, w, h, radius, tone } => ([x, y, w, h, radius, 0.0], tone, [x, y, x + w, y + h]),
            Shape::Ring { x, y, r, thick, tone } => ([x, y, r, thick, 0.0, 0.0], tone, [x - r, y - r, x + r, y + r]),
            Shape::Tri { points: [a, b, c], tone } => {
                let (xs, ys) = ([a.0, b.0, c.0], [a.1, b.1, c.1]);
                let (low, high) = (|v: [f32; 3]| v[0].min(v[1]).min(v[2]), |v: [f32; 3]| v[0].max(v[1]).max(v[2]));
                ([a.0, a.1, b.0, b.1, c.0, c.1], tone, [low(xs), low(ys), high(xs), high(ys)])
            }
        }
    }

    fn alike(a: &[Shape], b: &[Shape]) -> bool {
        let same = |(a, b): (&Shape, &Shape)| {
            let ((a_numbers, a_tone, _), (b_numbers, b_tone, _)) = (numbers(a), numbers(b));
            std::mem::discriminant(a) == std::mem::discriminant(b)
                && a_tone == b_tone
                && a_numbers.iter().zip(b_numbers).all(|(a, b)| (a - b).abs() < 0.01)
        };
        a.len() == b.len() && a.iter().zip(b).all(same)
    }

    /// How many shapes of this tone are drawn.
    fn toned(game: &Game, tone: Tone) -> usize {
        shapes(game).iter().filter(|shape| numbers(shape).1 == tone).count()
    }

    /// How many rounded rectangles this wide and of this tone are drawn.
    fn wide(game: &Game, width: f32, tone: Tone) -> usize {
        let is = |shape: &&Shape| matches!(shape, Shape::Rect { w, tone: its, .. } if *w == width && *its == tone);
        shapes(game).iter().filter(is).count()
    }

    fn snake(game: &mut Game) -> &mut Snake {
        let Play::Snake(snake) = &mut game.play else { panic!("not Snake") };
        snake
    }

    fn head(game: &mut Game) -> Cell {
        snake(game).cells.back().copied().unwrap_or_default()
    }

    fn maze(game: &mut Game) -> &mut Maze {
        let Play::Maze(maze) = &mut game.play else { panic!("not the maze") };
        maze
    }

    fn shooter(game: &mut Game) -> &mut Shooter {
        let Play::Shooter(shooter) = &mut game.play else { panic!("not the shooter") };
        shooter
    }

    #[test]
    fn a_new_game_waits_for_a_key() {
        let all = Held { left: true, right: true, up: true, down: true, fire: true };
        assert_eq!(Kind::ALL.map(Kind::name), ["Snake", "Orbit Run", "Star Drift"]);
        assert_eq!(Kind::ALL.map(Kind::id), ["snake", "maze", "shooter"]);
        for kind in Kind::ALL {
            let mut game = Game::new(kind, 7);
            let (before, (w, h)) = (shapes(&game), game.board());
            assert!(kind.how().len() < 60 && (w / h - 2.0).abs() < 0.1);
            run(&mut game, 1.0, 60, all);
            game.toggle_pause();
            game.pause();
            assert_eq!((game.kind(), game.phase(), game.score(), game.level()), (kind, Phase::Ready, 0, 1));
            assert_eq!(game.lives(), if kind == Kind::Snake { 1 } else { 3 });
            assert_eq!(shapes(&game), before);
            game.press(Key::Fire);
            assert_eq!(game.phase(), Phase::Playing);
            run(&mut game, 0.5, 60, NONE);
            assert_ne!(shapes(&game), before);
        }
    }

    #[test]
    fn the_frame_rate_does_not_change_the_game() {
        let held = Held { right: true, fire: true, ..NONE };
        for kind in Kind::ALL {
            let [slow, fast] = [60, 300].map(|fps| {
                let mut game = Game::new(kind, 42);
                game.press(Key::Down);
                run(&mut game, 1.0, fps, held);
                game.press(Key::Left);
                run(&mut game, 1.0, fps, held);
                // Half a step more, so neither is left sitting on the very edge of one.
                game.advance(SLICE / 2.0, held);
                game
            });
            assert_eq!((slow.score(), slow.lives(), slow.level()), (fast.score(), fast.lives(), fast.level()));
            assert!(alike(&shapes(&slow), &shapes(&fast)), "{kind:?} differs between 60 and 300 frames a second");
            // A stalled frame counts as a twentieth of a second, and a time that makes no sense as none.
            let [stalled, short] = [10.0, LONGEST_FRAME].map(|seconds| {
                let mut game = Game::new(kind, 3);
                game.press(Key::Right);
                for seconds in [seconds, f32::NAN, -1.0] {
                    game.advance(seconds, NONE);
                }
                game
            });
            assert!(alike(&shapes(&stalled), &shapes(&short)));
        }
    }

    #[test]
    fn pausing_stops_everything() {
        let held = Held { left: true, fire: true, ..NONE };
        for kind in Kind::ALL {
            let mut game = Game::new(kind, 11);
            game.press(Key::Up);
            run(&mut game, 0.5, 120, held);
            game.pause();
            let (before, score) = (shapes(&game), game.score());
            run(&mut game, 1.0, 120, held);
            game.press(Key::Down);
            game.press(Key::Fire);
            game.pause();
            assert_eq!((game.phase(), game.score()), (Phase::Paused, score));
            assert_eq!(shapes(&game), before);
            game.toggle_pause();
            assert_eq!(game.phase(), Phase::Playing);
            run(&mut game, 0.5, 120, held);
            assert_ne!(shapes(&game), before);
            game.toggle_pause();
            assert_eq!(game.phase(), Phase::Paused);
        }
    }

    #[test]
    fn nothing_is_drawn_off_the_board() {
        for kind in Kind::ALL {
            let (mut game, mut keys) = (Game::new(kind, 5), Rng::new(99));
            let (w, h) = game.board();
            for frame in 0..60 * 40 {
                if game.phase() == Phase::Over {
                    game = Game::new(kind, frame);
                }
                if frame % 9 == 0 {
                    game.press([Key::Left, Key::Right, Key::Up, Key::Down, Key::Fire][keys.below(5)]);
                }
                let held = Held { left: frame / 50 % 3 == 0, right: frame / 70 % 2 == 0, fire: frame / 30 % 2 == 0, ..NONE };
                game.advance(1.0 / 60.0, held);
                for shape in shapes(&game) {
                    let [x0, y0, x1, y1] = numbers(&shape).2;
                    assert!(x0 >= -1.0 && y0 >= -1.0 && x1 <= w + 1.0 && y1 <= h + 1.0, "{kind:?} drew {shape:?}");
                }
                // One amber thing in each game: the dot, the player, or the ship's shots.
                let amber = if kind == Kind::Shooter { shooter(&mut game).shots.len() } else { 1 };
                assert_eq!(toned(&game, Tone::Amber), amber);
            }
        }
    }

    #[test]
    fn snake_ignores_a_turn_straight_back_and_keeps_two_turns() {
        let mut game = Game::new(Kind::Snake, 1);
        snake(&mut game).dot = (0, 0);
        game.press(Key::Left);
        run(&mut game, 0.5, 60, NONE);
        assert_eq!((game.phase(), head(&mut game)), (Phase::Playing, (21, 8)));
        // Up and then straight back down: only the first is taken, and it carries on up.
        game.press(Key::Up);
        game.press(Key::Down);
        run(&mut game, 0.45, 60, NONE);
        assert_eq!((head(&mut game), snake(&mut game).dir), ((22, 5), UP));
        // Three quick turns: the first two are made, one cell apart. The third was one too many.
        for key in [Key::Left, Key::Down, Key::Right] {
            game.press(key);
        }
        run(&mut game, 0.45, 60, NONE);
        assert_eq!((head(&mut game), snake(&mut game).dir), ((21, 6), DOWN));
    }

    #[test]
    fn snake_grows_and_scores_when_it_eats() {
        let mut game = Game::new(Kind::Snake, 1);
        snake(&mut game).dot = (19, 8);
        game.press(Key::Right);
        run(&mut game, 0.5, 60, NONE);
        let (score, snake) = (game.score(), snake(&mut game));
        assert!(score >= 1 && snake.step < SNAKE_SLOWEST);
        assert_eq!(snake.cells.len() as u32, 4 + score);
        assert!(snake.dot != (19, 8) && !snake.cells.contains(&snake.dot));
        assert_eq!((toned(&game, Tone::Amber), toned(&game, Tone::Bright)), (1, 1));
    }

    #[test]
    fn snake_comes_back_in_at_the_other_edge() {
        let mut game = Game::new(Kind::Snake, 1);
        game.press(Key::Right);
        let mut wrapped = false;
        for _ in 0..240 {
            game.advance(1.0 / 60.0, NONE);
            assert!(snake(&mut game).cells.iter().all(|&(x, y)| (0..SNAKE_W).contains(&x) && (0..SNAKE_H).contains(&y)));
            wrapped |= head(&mut game).0 < 10;
            // No part of it is ever drawn as a bar from one edge to the other.
            assert!(shapes(&game).iter().all(|shape| matches!(shape, Shape::Rect { w, h, .. } if *w < 2.0 && *h < 2.0)));
        }
        assert!(wrapped && game.phase() == Phase::Playing);
    }

    #[test]
    fn snake_ends_when_it_runs_into_itself() {
        let mut game = Game::new(Kind::Snake, 1);
        snake(&mut game).cells = (5..18).map(|x| (x, 8)).collect();
        snake(&mut game).dot = (0, 0);
        for key in [Key::Down, Key::Left, Key::Up] {
            game.press(key);
        }
        run(&mut game, 1.0, 60, NONE);
        assert_eq!((game.phase(), game.lives(), game.score()), (Phase::Over, 1, 0));
        // It stopped short of itself, and stays put from then on.
        assert_eq!(head(&mut game), (16, 9));
        let before = shapes(&game);
        game.press(Key::Left);
        game.toggle_pause();
        run(&mut game, 1.0, 60, NONE);
        assert_eq!((game.phase(), shapes(&game)), (Phase::Over, before));
    }

    #[test]
    fn the_maze_is_whole_and_even() {
        let open_cells = || (0..MAZE_H).flat_map(|y| (0..MAZE_W).map(move |x| (x, y))).filter(|&cell| open(cell));
        assert!(MAZE.iter().all(|row| row.len() == MAZE_W as usize));
        // Every open cell can be reached from where the player starts.
        let mut seen = vec![marked(b'P')];
        let mut next = 0;
        while next < seen.len() {
            for cell in WAYS.map(|way| add(seen[next], way)) {
                if open(cell) && !seen.contains(&cell) {
                    seen.push(cell);
                }
            }
            next += 1;
        }
        assert_eq!(seen.len(), open_cells().count());
        for (x, y) in open_cells() {
            // The same left to right and top to bottom, and no dead ends: two ways out of every cell.
            assert!(open((MAZE_W - 1 - x, y)) && open((x, MAZE_H - 1 - y)));
            assert!(WAYS.iter().filter(|&&way| open(add((x, y), way))).count() >= 2, "({x}, {y}) is a dead end");
        }
        let count = |mark: u8| MAZE.iter().flat_map(|row| row.bytes()).filter(|&byte| byte == mark).count();
        assert_eq!([b'o', b'P', b'1', b'2', b'3'].map(count), [4, 1, 1, 1, 1]);
        let mut game = Game::new(Kind::Maze, 1);
        let maze = maze(&mut game);
        // A dot on every open cell but the player's, so every dot can be reached.
        assert_eq!((maze.dots_left as usize, maze.dots.iter().filter(|&&dot| dot == 2).count()), (seen.len() - 1, 4));
        assert!(open_cells().all(|(x, y)| (maze.dots[(y * MAZE_W + x) as usize] == 0) == ((x, y) == marked(b'P'))));
        assert!(maze.walls.len() < 60, "{} wall shapes", maze.walls.len());
        // The chasers start a good way from the player.
        let home = marked(b'P');
        assert!(maze.chasers.iter().all(|chaser| (chaser.walker.from.0 - home.0).abs() + (chaser.walker.from.1 - home.1).abs() >= 8));
    }

    #[test]
    fn maze_player_cannot_walk_through_walls() {
        let mut game = Game::new(Kind::Maze, 3);
        // There is wall straight above the start. (No chasers yet, so nothing gets in the way.)
        maze(&mut game).chasers.clear();
        game.press(Key::Up);
        run(&mut game, 0.3, 60, Held { up: true, ..NONE });
        assert_eq!(maze(&mut game).player, Walker::at(marked(b'P')));
        // Left along the corridor with up asked for: it turns up at the first opening, at x = 11.
        game.press(Key::Left);
        run(&mut game, 0.1, 60, NONE);
        game.press(Key::Up);
        run(&mut game, 0.7, 60, NONE);
        let before = maze(&mut game).player;
        assert!(before.to.0 == 11 && before.to.1 < 11, "{before:?}");
        // Asking for the way straight back turns it round at once, between cells.
        game.press(Key::Down);
        game.advance(1.0 / 300.0, NONE);
        let after = maze(&mut game).player;
        assert_eq!((after.from, after.to), (before.to, before.from));
        // Two opposite keys down together don't hold it up, and a held key alone is enough to move.
        run(&mut game, 0.3, 60, NONE);
        game.press(Key::Left);
        run(&mut game, 0.2, 60, Held { left: true, right: true, ..NONE });
        assert_eq!(maze(&mut game).player.from, (10, 11));
        maze(&mut game).want = None;
        run(&mut game, 0.6, 60, Held { right: true, ..NONE });
        assert!(maze(&mut game).player.from.0 > 11);
        // Wandering at random with the chasers back, nobody is ever in a wall or cuts a corner.
        maze(&mut game).send_home(1);
        let mut keys = Rng::new(8);
        for frame in 0..60 * 30 {
            if frame % 7 == 0 {
                game.press([Key::Left, Key::Right, Key::Up, Key::Down][keys.below(4)]);
            }
            game.advance(1.0 / 60.0, NONE);
            let maze = maze(&mut game);
            for walker in maze.chasers.iter().map(|chaser| &chaser.walker).chain([&maze.player]) {
                assert!(open(walker.from) && open(walker.to), "{walker:?} is in a wall");
                assert!(walker.way().0.abs() + walker.way().1.abs() <= 1);
            }
        }
        assert!(game.score() > 0);
    }

    #[test]
    fn maze_big_dot_lets_the_player_eat_the_chasers() {
        let mut game = Game::new(Kind::Maze, 4);
        // Before it, the chasers are bright squares, and the player is the only amber thing.
        assert_eq!((wide(&game, 0.72, Tone::Bright), wide(&game, 0.72, Tone::Body), toned(&game, Tone::Amber)), (2, 0, 1));
        maze(&mut game).player = Walker::at((4, 3));
        game.press(Key::Left);
        run(&mut game, 0.3, 60, NONE);
        assert!(maze(&mut game).hunt > 0.0 && game.score() >= 5);
        assert!(maze(&mut game).chasers.iter().all(|chaser| chaser.weak));
        // They are drawn hollow now, and the three big dots left are the only bright things.
        assert_eq!((wide(&game, 0.72, Tone::Bright), wide(&game, 0.72, Tone::Body)), (0, 4));
        assert_eq!((toned(&game, Tone::Amber), toned(&game, Tone::Bright)), (1, 3));
        // One that is touched is eaten, for ten and then twenty, and stays away a while.
        maze(&mut game).dots.fill(0);
        let (score, lives, at) = (game.score(), game.lives(), maze(&mut game).player);
        maze(&mut game).chasers[0].walker = at;
        run(&mut game, 0.05, 60, NONE);
        assert_eq!((game.score() - score, game.lives()), (10, lives));
        assert!(!maze(&mut game).chasers[0].here() && maze(&mut game).chasers[1].here());
        let at = maze(&mut game).player;
        maze(&mut game).chasers[1].walker = at;
        run(&mut game, 0.05, 60, NONE);
        assert_eq!((game.score() - score, game.lives()), (30, lives));
        // Back from being away, it is a chaser again, hunt or no hunt.
        maze(&mut game).player = Walker::at(marked(b'P'));
        maze(&mut game).want = None;
        run(&mut game, AWAY_SECONDS, 60, NONE);
        assert!(maze(&mut game).hunt > 0.0, "the hunt is still on");
        assert!(maze(&mut game).chasers.iter().all(|chaser| chaser.here() && !chaser.weak));
        // And when the hunt is over, nothing is weak.
        maze(&mut game).chasers[0].weak = true;
        run(&mut game, HUNT_SECONDS, 60, NONE);
        assert!(maze(&mut game).hunt <= 0.0 && maze(&mut game).chasers.iter().all(|chaser| !chaser.weak));
    }

    #[test]
    fn maze_weak_chasers_run_from_the_player() {
        let mut rng = Rng::new(3);
        let far = |walker: &Walker| (walker.to.0 - 1).abs() + (walker.to.1 - 13).abs();
        let (mut chasing, mut running) = (Walker::at((15, 7)), Walker::at((15, 7)));
        for _ in 0..1200 {
            walk_chaser(&mut chasing, (1, 13), 0.05, false, &mut rng);
            walk_chaser(&mut running, (1, 13), 0.05, true, &mut rng);
        }
        assert!(far(&chasing) < 10 && far(&running) > 20, "{chasing:?} {running:?}");
    }

    #[test]
    fn maze_touch_costs_a_life_and_the_last_ends_it() {
        let mut game = Game::new(Kind::Maze, 6);
        game.press(Key::Fire);
        for _ in 0..60 * 120 {
            if game.lives() < 3 {
                break;
            }
            game.advance(1.0 / 60.0, NONE);
        }
        // Standing still, it is found. Everything holds for a second, then goes back to its start.
        assert_eq!((game.lives(), game.phase()), (2, Phase::Playing));
        let held_still = shapes(&game);
        run(&mut game, 0.9, 60, NONE);
        assert_eq!(shapes(&game), held_still);
        run(&mut game, 0.2, 60, NONE);
        assert_eq!(maze(&mut game).player, Walker::at(marked(b'P')));
        assert!(maze(&mut game).chasers.iter().all(|chaser| chaser.walker.from.1 <= 4));
        run(&mut game, 240.0, 60, NONE);
        assert_eq!((game.lives(), game.phase(), game.score()), (0, Phase::Over, 0));
    }

    #[test]
    fn maze_clearing_the_dots_starts_the_next_level() {
        let mut game = Game::new(Kind::Maze, 9);
        game.press(Key::Fire);
        for level in 2..=3 {
            let (score, maze_now) = (game.score(), maze(&mut game));
            maze_now.dots.fill(0);
            maze_now.dots[(11 * MAZE_W + 14) as usize] = 1;
            (maze_now.dots_left, maze_now.rest, maze_now.player) = (1, 0.0, Walker::at(marked(b'P')));
            game.press(Key::Left);
            run(&mut game, 0.3, 60, NONE);
            assert_eq!((game.level(), game.score(), game.lives()), (level, score + 21, 3));
            assert_eq!((maze(&mut game).dots_left, maze(&mut game).chasers.len()), (244, if level >= 3 { 3 } else { 2 }));
            assert_eq!(maze(&mut game).player, Walker::at(marked(b'P')));
        }
        assert!((chaser_pace(1) - 0.8).abs() < 1e-6 && (chaser_pace(3) - 0.92).abs() < 1e-6 && chaser_pace(40) == 1.05);
    }

    /// A game with one enemy, hanging straight above the ship, and no more to come.
    fn one_enemy(tough: bool) -> Game {
        let mut game = Game::new(Kind::Shooter, 1);
        let hits_left = if tough { 2 } else { 1 };
        shooter(&mut game).to_come = 0;
        shooter(&mut game).enemies.push(Enemy { home: SKY_W / 2.0, reach: 0.0, swing: 1.0, turn: 0.0, y: 8.0, hits_left, tough });
        game
    }

    #[test]
    fn shooter_shot_removes_an_enemy_and_scores() {
        let mut game = one_enemy(false);
        game.press(Key::Fire);
        assert_eq!((shooter(&mut game).shots.len(), toned(&game, Tone::Amber)), (1, 1));
        run(&mut game, 0.5, 60, NONE);
        assert!(shooter(&mut game).enemies.is_empty() && shooter(&mut game).shots.is_empty());
        assert_eq!((game.score(), game.lives(), game.level()), (1, 3, 1));
        // With the wave cleared, the next starts a second later, larger and faster.
        run(&mut game, 1.2, 60, NONE);
        assert_eq!((game.level(), shooter(&mut game).enemies.len() as u32 + shooter(&mut game).to_come), (2, 8));
        assert_eq!([1, 2, 5, 6, 7, 90].map(wave_size), [6, 8, 14, 16, 16, 16]);
        assert!((drift(2) / drift(1) - 1.08).abs() < 1e-4);
    }

    #[test]
    fn shooter_tough_enemy_takes_two_shots() {
        let mut game = one_enemy(true);
        game.press(Key::Fire);
        assert_eq!(wide(&game, 1.5, Tone::Wall), 1);
        run(&mut game, 0.3, 60, FIRE);
        assert_eq!((shooter(&mut game).enemies[0].hits_left, game.score()), (1, 0));
        assert_eq!(wide(&game, 1.5, Tone::Body), 1);
        run(&mut game, 0.3, 60, FIRE);
        assert!(shooter(&mut game).enemies.is_empty() && game.score() == 1);
        // Held down, it fires once every 0.22 seconds: the first shot and four more in a second.
        let (mut game, mut fired) = (Game::new(Kind::Shooter, 1), 0);
        for _ in 0..300 {
            let before = shooter(&mut game).reload;
            if game.phase() == Phase::Ready {
                game.press(Key::Fire);
            }
            game.advance(1.0 / 300.0, FIRE);
            fired += u32::from(shooter(&mut game).reload > before);
        }
        assert_eq!(fired, 5);
    }

    #[test]
    fn shooter_ship_stays_on_the_board() {
        let mut game = Game::new(Kind::Shooter, 1);
        game.press(Key::Left);
        for (held, edge) in [(Held { left: true, ..NONE }, SHIP_HALF), (Held { right: true, ..NONE }, SKY_W - SHIP_HALF)] {
            run(&mut game, 0.5, 144, held);
            assert!((shooter(&mut game).ship - edge).abs() > 1.0, "14 units a second, not straight to the edge");
            run(&mut game, 3.0, 144, held);
            assert_eq!(shooter(&mut game).ship, edge);
            let Some(Shape::Tri { points, tone: Tone::Bright }) = shapes(&game).last().copied() else { panic!("no ship") };
            assert!(points.iter().all(|&(x, y)| (0.0..=SKY_W).contains(&x) && (0.0..=SKY_H).contains(&y)));
        }
    }

    #[test]
    fn shooter_ends_when_three_enemies_land() {
        let mut game = Game::new(Kind::Shooter, 2);
        game.press(Key::Left);
        run(&mut game, 5.0, 60, NONE);
        // They come in a few at a time, each swaying on a path of its own.
        let enemies = &shooter(&mut game).enemies;
        assert!(enemies.len() == 6 && enemies.iter().any(|enemy| enemy.y > 4.0) && enemies.iter().any(|enemy| enemy.y < 3.0));
        assert!(enemies.iter().all(|a| enemies.iter().filter(|b| a.turn == b.turn && a.swing == b.swing).count() == 1));
        run(&mut game, 30.0, 60, NONE);
        assert_eq!((game.phase(), game.lives(), game.score()), (Phase::Over, 0, 0));
        assert_eq!(toned(&game, Tone::Dim), STARS);
    }
}
