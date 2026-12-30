//! Orbit's own symbols, drawn as shapes on a 24-unit grid instead of taken from the Windows icon
//! font, whose thin strokes look like Windows rather than like Orbit. Each is a few strokes, drawn
//! smooth by measuring how far every pixel is from them. They keep the icon font's code points, so
//! a symbol Orbit hasn't drawn still comes from the font.

use crate::gfx::{Backbuffer, Rgb, blend_coverage};
use windows::Win32::Foundation::RECT;

type P = (f32, f32);

#[derive(Clone)]
enum Shape {
    /// A line through these points, closed back to the first or not.
    Path(Vec<P>, bool),
    /// Part of a circle, from one angle to another, clockwise in degrees from three o'clock.
    Arc(P, f32, f32, f32),
    Ring(P, f32),
    /// A filled circle.
    Dot(P, f32),
    /// A rounded rectangle's outline: left, top, width, height, corner radius.
    Frame(f32, f32, f32, f32, f32),
    /// A filled shape.
    Fill(Vec<P>),
    /// The outline of a circle with another bitten out of it.
    Moon(P, f32, P, f32),
}

use Shape::*;

fn line(a: P, b: P) -> Shape {
    Path(vec![a, b], false)
}

fn open(points: &[P]) -> Shape {
    Path(points.to_vec(), false)
}

/// A curve from `a` to `b` pulled towards `pull`, as points.
fn curve(a: P, pull: P, b: P, into: &mut Vec<P>) {
    for step in 1..=10 {
        let t = step as f32 / 10.0;
        let u = 1.0 - t;
        into.push((u * u * a.0 + 2.0 * u * t * pull.0 + t * t * b.0, u * u * a.1 + 2.0 * u * t * pull.1 + t * t * b.1));
    }
}

/// `points` with each corner cut back by up to `radius` units and bent round, so lines meet in a
/// curve rather than a point, as the rest of Orbit's shapes do. A short side takes less, so two
/// corners never overlap. An open line keeps its two ends.
fn soften(points: &[P], radius: f32, closed: bool) -> Vec<P> {
    let count = points.len();
    if count < 3 {
        return points.to_vec();
    }
    let distance = |a: P, b: P| (b.0 - a.0).hypot(b.1 - a.1);
    let mut out = Vec::with_capacity(count * 7);
    for at in 0..count {
        let corner = points[at];
        if !closed && (at == 0 || at == count - 1) {
            out.push(corner);
            continue;
        }
        let (before, after) = (points[(at + count - 1) % count], points[(at + 1) % count]);
        let (into, out_of) = (distance(before, corner), distance(corner, after));
        let cut = radius.min(into / 2.0).min(out_of / 2.0);
        if cut < 0.05 {
            out.push(corner);
            continue;
        }
        let a = (corner.0 + (before.0 - corner.0) / into * cut, corner.1 + (before.1 - corner.1) / into * cut);
        let b = (corner.0 + (after.0 - corner.0) / out_of * cut, corner.1 + (after.1 - corner.1) / out_of * cut);
        out.push(a);
        // Six steps is round enough for a corner this small.
        for step in 1..=6 {
            let t = step as f32 / 6.0;
            let u = 1.0 - t;
            out.push((u * u * a.0 + 2.0 * u * t * corner.0 + t * t * b.0, u * u * a.1 + 2.0 * u * t * corner.1 + t * t * b.1));
        }
    }
    out
}

fn round_open(points: &[P], radius: f32) -> Shape {
    Path(soften(points, radius, false), false)
}

fn round_closed(points: &[P], radius: f32) -> Shape {
    Path(soften(points, radius, true), true)
}

fn at(center: P, radius: f32, degrees: f32) -> P {
    let angle = degrees.to_radians();
    (center.0 + radius * angle.cos(), center.1 + radius * angle.sin())
}

/// Two short strokes making an arrowhead at `tip`, pointing at `degrees`.
fn head(tip: P, degrees: f32, length: f32) -> Shape {
    open(&[at(tip, length, degrees + 180.0 - 42.0), tip, at(tip, length, degrees + 180.0 + 42.0)])
}

fn star() -> Vec<P> {
    (0..10).map(|k| at((12.0, 12.6), if k % 2 == 0 { 9.5 } else { 4.6 }, -90.0 + k as f32 * 36.0)).collect()
}

fn brace(mirror: bool) -> Shape {
    let x = |value: f32| if mirror { 24.0 - value } else { value };
    let mut points = vec![(x(9.5), 3.5)];
    curve((x(9.5), 3.5), (x(7.0), 3.5), (x(7.0), 6.5), &mut points);
    points.push((x(7.0), 9.8));
    curve((x(7.0), 9.8), (x(7.0), 12.0), (x(4.8), 12.0), &mut points);
    curve((x(4.8), 12.0), (x(7.0), 12.0), (x(7.0), 14.2), &mut points);
    points.push((x(7.0), 17.5));
    curve((x(7.0), 17.5), (x(7.0), 20.5), (x(9.5), 20.5), &mut points);
    Path(points, false)
}

fn shapes(glyph: char) -> Option<Vec<Shape>> {
    Some(match glyph {
        // Search
        '\u{E721}' => vec![Ring((10.5, 10.5), 6.5), line((15.4, 15.4), (20.0, 20.0))],
        // Game: a controller, with its cross on the left and two buttons on the right
        '\u{E7FC}' => vec![
            Frame(2.5, 6.5, 19.0, 11.0, 5.5),
            line((6.3, 12.0), (10.3, 12.0)),
            line((8.3, 10.0), (8.3, 14.0)),
            Dot((14.6, 13.4), 1.15),
            Dot((17.5, 10.6), 1.15),
        ],
        // Filter: a funnel
        '\u{E71C}' => vec![round_closed(&[(3.5, 4.5), (20.5, 4.5), (14.0, 12.5), (14.0, 19.0), (10.0, 20.5), (10.0, 12.5)], 1.8)],
        // Note
        '\u{E70B}' => vec![
            Frame(4.5, 3.0, 15.0, 18.0, 4.0),
            line((8.5, 8.5), (15.5, 8.5)),
            line((8.5, 12.5), (15.5, 12.5)),
            line((8.5, 16.5), (12.0, 16.5)),
        ],
        // Snippet
        '\u{E943}' => vec![brace(false), brace(true)],
        // Clipboard, with lines of what's on it
        '\u{E77F}' => {
            let mut out = clipboard();
            out.extend([line((8.5, 11.5), (15.5, 11.5)), line((8.5, 15.5), (13.0, 15.5))]);
            out
        }
        // Calculator
        '\u{E8EF}' => {
            let mut out = vec![Frame(5.0, 2.5, 14.0, 19.0, 3.8), Frame(8.25, 5.75, 7.5, 3.5, 1.75)];
            // Four keys, not six, which run together when small.
            for y in [13.25, 17.25] {
                for x in [9.5, 14.5] {
                    out.push(Dot((x, y), 1.3));
                }
            }
            out
        }
        // Money
        '\u{E825}' => vec![Frame(2.5, 6.0, 19.0, 12.0, 3.5), Ring((12.0, 12.0), 2.6), Dot((6.4, 12.0), 1.15), Dot((17.6, 12.0), 1.15)],
        // Sun
        '\u{E706}' => {
            let mut out = vec![Ring((12.0, 12.0), 4.0)];
            for k in 0..8 {
                let degrees = k as f32 * 45.0;
                out.push(line(at((12.0, 12.0), 7.2, degrees), at((12.0, 12.0), 9.4, degrees)));
            }
            out
        }
        // Speed
        '\u{EC4A}' => vec![
            Arc((12.0, 15.0), 9.0, 180.0, 360.0),
            line((3.0, 15.0), (3.0, 16.5)),
            line((21.0, 15.0), (21.0, 16.5)),
            line((12.0, 15.0), (16.6, 9.6)),
            Dot((12.0, 15.0), 2.0),
        ],
        // Link
        '\u{E71B}' => vec![
            Arc((7.0, 12.0), 4.5, 90.0, 270.0),
            line((7.0, 7.5), (9.5, 7.5)),
            line((7.0, 16.5), (9.5, 16.5)),
            Arc((17.0, 12.0), 4.5, 270.0, 450.0),
            line((14.5, 7.5), (17.0, 7.5)),
            line((14.5, 16.5), (17.0, 16.5)),
            line((8.5, 12.0), (15.5, 12.0)),
        ],
        // Globe
        '\u{E774}' => {
            let meridian: Vec<P> = (0..48).map(|k| at((0.0, 0.0), 1.0, k as f32 * 7.5)).map(|(x, y)| (12.0 + x * 4.2, 12.0 + y * 9.0)).collect();
            vec![Ring((12.0, 12.0), 9.0), line((3.0, 12.0), (21.0, 12.0)), Path(meridian, true)]
        }
        // Copy: the copy in front, and the corners of the one behind rounded like it
        '\u{E8C8}' => {
            let behind = round_open(&[(15.5, 8.5), (15.5, 3.0), (3.0, 3.0), (3.0, 15.5), (8.5, 15.5)], 3.2);
            vec![Frame(8.5, 8.5, 12.5, 12.5, 3.2), behind]
        }
        // Pin: a push pin, with a rounded cap, a waist that flares out to its base, and the needle
        '\u{E718}' => {
            let mut left = vec![(9.0, 6.0), (9.0, 10.0)];
            curve((9.0, 10.0), (9.0, 11.8), (7.4, 12.6), &mut left);
            curve((7.4, 12.6), (5.0, 13.8), (5.0, 16.0), &mut left);
            left.push((5.0, 16.5));
            let mut body = left.clone();
            body.extend(left.iter().rev().map(|&(x, y)| (24.0 - x, y)));
            vec![Path(body, false), Frame(7.5, 2.5, 9.0, 3.5, 1.75), line((12.0, 16.5), (12.0, 21.5))]
        }
        // Delete
        '\u{E74D}' => vec![
            line((4.5, 6.0), (19.5, 6.0)),
            round_open(&[(9.0, 6.0), (9.0, 3.5), (15.0, 3.5), (15.0, 6.0)], 1.5),
            round_open(&[(5.75, 6.0), (6.75, 20.75), (17.25, 20.75), (18.25, 6.0)], 3.2),
            line((10.0, 10.5), (10.0, 16.5)),
            line((14.0, 10.5), (14.0, 16.5)),
        ],
        // Edit
        '\u{E70F}' => vec![round_closed(&[(16.5, 3.5), (20.5, 7.5), (8.5, 19.5), (3.5, 20.5), (4.5, 15.5)], 1.6), line((14.0, 6.0), (18.0, 10.0))],
        // Folder
        '\u{E8B7}' => vec![round_closed(&[(3.5, 5.0), (9.0, 5.0), (11.5, 7.5), (20.5, 7.5), (20.5, 19.0), (3.5, 19.0)], 3.5)],
        // File
        '\u{E8A5}' => vec![round_closed(&[(5.5, 3.0), (12.0, 3.0), (18.5, 9.5), (18.5, 21.0), (5.5, 21.0)], 3.0), round_open(&[(12.0, 3.5), (12.0, 9.5), (18.0, 9.5)], 1.2)],
        // Hide
        '\u{ED1A}' => {
            let mut eye = vec![(2.5, 12.0)];
            curve((2.5, 12.0), (12.0, 3.0), (21.5, 12.0), &mut eye);
            curve((21.5, 12.0), (12.0, 21.0), (2.5, 12.0), &mut eye);
            // The eye stops short of the line across it, and only half the pupil shows, so it
            // stays clear when small.
            let (from, to) = ((3.5, 3.5), (20.5, 20.5));
            let mut out = cut_around(&eye, true, from, to, 3.0);
            out.extend([Arc((12.0, 12.0), 3.2, 80.0, 190.0), line(from, to)]);
            out
        }
        // Shield
        '\u{E83D}' => {
            let mut outline = vec![(12.0, 2.5), (19.5, 5.5), (19.5, 11.0)];
            curve((19.5, 11.0), (19.5, 18.5), (12.0, 21.5), &mut outline);
            curve((12.0, 21.5), (4.5, 18.5), (4.5, 11.0), &mut outline);
            outline.push((4.5, 5.5));
            vec![Path(soften(&outline, 2.4, true), true), open(&[(8.6, 12.0), (11.0, 14.4), (15.4, 9.6)])]
        }
        // Tag
        '\u{E8EC}' => vec![round_closed(&[(3.5, 3.5), (11.5, 3.5), (20.5, 12.5), (12.5, 20.5), (3.5, 11.5)], 2.2), Dot((8.0, 8.0), 1.5)],
        // Play
        '\u{E768}' => vec![round_closed(&[(7.5, 4.5), (19.5, 12.0), (7.5, 19.5)], 2.6)],
        // Add
        '\u{E710}' => vec![line((12.0, 5.0), (12.0, 19.0)), line((5.0, 12.0), (19.0, 12.0))],
        // End task, Stop and Cancel: a cross in a circle
        '\u{E711}' => vec![Ring((12.0, 12.0), 8.5), line((9.2, 9.2), (14.8, 14.8)), line((14.8, 9.2), (9.2, 14.8))],
        // Info
        '\u{E946}' => vec![Ring((12.0, 12.0), 9.0), line((12.0, 11.0), (12.0, 16.5)), Dot((12.0, 7.75), 1.3)],
        // Warning
        '\u{E7BA}' => vec![round_closed(&[(12.0, 3.5), (21.5, 20.0), (2.5, 20.0)], 3.5), line((12.0, 9.5), (12.0, 13.5)), Dot((12.0, 16.75), 1.3)],
        // Back and forward
        '\u{E72B}' => vec![line((19.0, 12.0), (5.0, 12.0)), open(&[(11.0, 6.0), (5.0, 12.0), (11.0, 18.0)])],
        '\u{E72A}' => vec![line((5.0, 12.0), (19.0, 12.0)), open(&[(13.0, 6.0), (19.0, 12.0), (13.0, 18.0)])],
        // Check
        '\u{E73E}' => vec![open(&[(4.5, 12.5), (9.5, 17.5), (19.5, 7.0)])],
        // Picture
        '\u{EB9F}' => vec![
            Frame(3.0, 4.0, 18.0, 16.0, 3.8),
            Ring((8.5, 9.5), 1.8),
            round_open(&[(3.5, 17.5), (9.0, 12.0), (14.0, 17.0), (16.5, 14.5), (19.75, 17.75)], 1.6),
        ],
        // Terminal
        '\u{E756}' => vec![Frame(2.5, 4.0, 19.0, 16.0, 3.8), open(&[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)]), line((12.5, 15.0), (17.0, 15.0))],
        // Keyboard: a row of four keys and the space bar. Three keys read as a face.
        '\u{E765}' => vec![
            Frame(2.5, 5.5, 19.0, 13.0, 3.5),
            Dot((6.75, 9.75), 1.1),
            Dot((10.25, 9.75), 1.1),
            Dot((13.75, 9.75), 1.1),
            Dot((17.25, 9.75), 1.1),
            line((8.0, 14.5), (16.0, 14.5)),
        ],
        // Typing test: a keyboard rushing along, with lines streaming off behind it.
        '\u{F113}' => vec![
            Frame(6.5, 6.0, 15.0, 12.0, 3.2),
            Dot((10.25, 10.0), 1.1),
            Dot((14.0, 10.0), 1.1),
            Dot((17.75, 10.0), 1.1),
            line((11.0, 14.25), (17.0, 14.25)),
            line((1.75, 8.5), (3.75, 8.5)),
            line((0.75, 12.0), (3.75, 12.0)),
            line((1.75, 15.5), (3.75, 15.5)),
        ],
        // Chat, for AI: a speech bubble with its tail at the bottom left, and three dots in it
        '\u{E8F2}' => vec![
            round_closed(&[(3.5, 4.5), (20.5, 4.5), (20.5, 16.0), (11.0, 16.0), (6.5, 20.0), (7.0, 16.0), (3.5, 16.0)], 3.0),
            Dot((8.25, 10.25), 1.2),
            Dot((12.0, 10.25), 1.2),
            Dot((15.75, 10.25), 1.2),
        ],
        // Music: two notes on one beam
        '\u{E8D6}' => vec![
            line((9.0, 17.5), (9.0, 6.0)),
            line((19.0, 15.5), (19.0, 4.0)),
            line((9.0, 6.0), (19.0, 4.0)),
            Ring((6.5, 17.5), 2.5),
            Ring((16.5, 15.5), 2.5),
        ],
        // Heart
        '\u{EB51}' => vec![Path(soften(&[(12.0, 20.0), (3.8, 11.8), (3.8, 7.6), (7.0, 4.6), (9.6, 4.6), (12.0, 7.4), (14.4, 4.6), (17.0, 4.6), (20.2, 7.6), (20.2, 11.8)], 2.2, true), true)],
        // Star, and filled
        '\u{E734}' => vec![Path(soften(&star(), 2.0, true), true)],
        '\u{E735}' => vec![Path(soften(&star(), 2.0, true), true), Fill(soften(&star(), 2.0, true))],
        // Chevrons
        '\u{E70E}' => vec![open(&[(5.5, 15.0), (12.0, 8.5), (18.5, 15.0)])],
        '\u{E70D}' => vec![open(&[(5.5, 9.0), (12.0, 15.5), (18.5, 9.0)])],
        // Arrows up and down, for keycaps
        '\u{E74A}' => vec![line((12.0, 19.5), (12.0, 5.0)), open(&[(6.0, 11.0), (12.0, 5.0), (18.0, 11.0)])],
        '\u{E74B}' => vec![line((12.0, 4.5), (12.0, 19.0)), open(&[(6.0, 13.0), (12.0, 19.0), (18.0, 13.0)])],
        // Enter
        '\u{E751}' => vec![round_open(&[(19.0, 5.0), (19.0, 13.5), (5.0, 13.5)], 3.0), open(&[(9.5, 9.0), (5.0, 13.5), (9.5, 18.0)])],
        // Key
        '\u{E8D7}' => vec![
            Ring((7.5, 16.5), 4.5),
            line((10.7, 13.3), (20.0, 4.0)),
            line((17.0, 7.0), (19.75, 9.75)),
            line((14.25, 9.75), (16.5, 12.0)),
        ],
        // Refresh: round clockwise, ending at the top in an arrowhead that points along the circle
        '\u{E72C}' => vec![Arc((12.0, 12.5), 7.5, 330.0, 630.0), round_open(&[(9.03, 7.68), (12.0, 5.0), (9.03, 2.32)], 0.8)],
        // Emoji
        '\u{E76E}' => vec![Ring((12.0, 12.0), 9.0), Dot((9.0, 9.75), 1.3), Dot((15.0, 9.75), 1.3), Arc((12.0, 12.0), 5.0, 30.0, 150.0)],
        // Settings: a gear with six soft teeth
        '\u{E713}' => {
            let mut gear = Vec::new();
            for k in 0..6 {
                let middle = k as f32 * 60.0;
                gear.push(at((12.0, 12.0), 7.2, middle - 22.0));
                gear.push(at((12.0, 12.0), 9.3, middle - 10.0));
                gear.push(at((12.0, 12.0), 9.3, middle + 10.0));
                gear.push(at((12.0, 12.0), 7.2, middle + 22.0));
            }
            vec![Path(soften(&gear, 1.2, true), true), Ring((12.0, 12.0), 3.0)]
        }
        // Power
        '\u{E7E8}' => vec![Arc((12.0, 13.0), 8.0, 300.0, 600.0), line((12.0, 3.0), (12.0, 11.5))],
        // Pulse, for diagnostics
        '\u{E9D9}' => vec![round_open(&[(2.5, 12.0), (6.5, 12.0), (9.5, 5.5), (14.5, 18.5), (17.5, 12.0), (21.5, 12.0)], 1.4)],
        // Help
        '\u{E897}' => {
            let end = at((12.0, 9.75), 2.75, 45.0);
            vec![Ring((12.0, 12.0), 9.0), Arc((12.0, 9.75), 2.75, 180.0, 405.0), open(&[end, (12.0, 13.25), (12.0, 14.0)]), Dot((12.0, 17.0), 1.3)]
        }
        // Lock
        '\u{E72E}' => vec![
            Frame(5.0, 10.5, 14.0, 11.0, 2.8),
            Arc((12.0, 8.0), 4.0, 180.0, 360.0),
            line((8.0, 8.0), (8.0, 10.5)),
            line((16.0, 8.0), (16.0, 10.5)),
            Dot((12.0, 16.0), 1.3),
        ],
        // Moon, for sleep
        '\u{E708}' => vec![Moon((11.5, 12.5), 8.5, (17.0, 7.0), 7.0)],
        // Laptop
        '\u{E7F8}' => vec![Frame(4.5, 5.0, 15.0, 10.5, 3.0), line((2.5, 19.0), (21.5, 19.0))],
        // Bolt
        '\u{E945}' => vec![round_closed(&[(13.5, 2.5), (5.0, 13.5), (11.0, 13.5), (10.0, 21.5), (19.0, 10.0), (13.0, 10.0)], 1.6)],
        // A window and where it goes on the screen
        '\u{F101}' => window_in(&[(5.5, 7.5), (11.0, 7.5), (11.0, 16.5), (5.5, 16.5)]),
        '\u{F102}' => window_in(&[(13.0, 7.5), (18.5, 7.5), (18.5, 16.5), (13.0, 16.5)]),
        '\u{F103}' => window_in(&[(5.5, 7.5), (18.5, 7.5), (18.5, 11.0), (5.5, 11.0)]),
        '\u{F104}' => window_in(&[(5.5, 13.0), (18.5, 13.0), (18.5, 16.5), (5.5, 16.5)]),
        '\u{F105}' => window_in(&[(5.5, 7.5), (18.5, 7.5), (18.5, 16.5), (5.5, 16.5)]),
        '\u{F106}' => window_in(&[(7.0, 9.0), (17.0, 9.0), (17.0, 15.0), (7.0, 15.0)]),
        '\u{F107}' => window_in(&[(9.0, 10.0), (15.0, 10.0), (15.0, 14.0), (9.0, 14.0)]),
        // To the next display: a screen on its stand, with an arrow across it
        '\u{F108}' => vec![
            Frame(2.5, 3.5, 19.0, 13.0, 3.5),
            line((12.0, 16.5), (12.0, 20.5)),
            line((8.0, 20.5), (16.0, 20.5)),
            line((7.0, 10.0), (16.5, 10.0)),
            head((16.5, 10.0), 0.0, 3.8),
        ],
        // Light and dark: a circle, half filled
        '\u{F109}' => {
            let half: Vec<P> = (0..=18).map(|k| at((12.0, 12.0), 8.5, -90.0 + k as f32 * 10.0)).collect();
            vec![Ring((12.0, 12.0), 8.5), Fill(half)]
        }
        // Bluetooth
        '\u{F10A}' => vec![round_open(&[(6.5, 7.5), (17.0, 16.0), (12.0, 20.5), (12.0, 3.5), (17.0, 8.0), (6.5, 16.5)], 1.2)],
        // Wi-Fi
        '\u{F10B}' => vec![
            Arc((12.0, 19.0), 13.0, 228.0, 312.0),
            Arc((12.0, 19.0), 8.5, 228.0, 312.0),
            Arc((12.0, 19.0), 4.0, 228.0, 312.0),
            Dot((12.0, 19.0), 1.6),
        ],
        // Sound
        '\u{F10C}' => vec![
            round_closed(&[(3.5, 9.5), (7.5, 9.5), (12.5, 5.0), (12.5, 19.0), (7.5, 14.5), (3.5, 14.5)], 1.3),
            Arc((13.0, 12.0), 3.75, 305.0, 415.0),
            Arc((13.0, 12.0), 7.75, 305.0, 415.0),
        ],
        // Timer: an hourglass, its glass and ends one soft outline, with sand run into the bottom, so
        // it isn't taken for the stopwatch
        '\u{F10D}' => vec![
            round_closed(
                &[(6.0, 3.5), (18.0, 3.5), (18.0, 6.0), (12.8, 12.0), (18.0, 18.0), (18.0, 20.5), (6.0, 20.5), (6.0, 18.0), (11.2, 12.0), (6.0, 6.0)],
                2.0,
            ),
            Fill(soften(&[(9.5, 19.5), (14.5, 19.5), (12.0, 16.8)], 0.8, true)),
        ],
        // Stopwatch
        '\u{F10E}' => vec![
            Ring((12.0, 13.5), 8.0),
            line((12.0, 13.5), (15.0, 10.5)),
            line((9.5, 2.5), (14.5, 2.5)),
            line((12.0, 2.5), (12.0, 5.5)),
            line((18.0, 6.5), (19.5, 5.0)),
        ],
        // Eyedropper: a glass tube from the tip, a collar, and the bulb you squeeze
        '\u{F10F}' => {
            let (base, top, radius) = ((15.3, 8.7), (18.6, 5.4), 2.4);
            let mut bulb: Vec<P> = (0..=12).map(|k| at(top, radius, 45.0 - k as f32 * 15.0)).collect();
            bulb.extend((0..=12).map(|k| at(base, radius, 225.0 - k as f32 * 15.0)));
            vec![
                round_open(&[(12.0, 9.0), (3.5, 17.5), (3.5, 20.5), (6.5, 20.5), (15.0, 12.0)], 1.3),
                line((10.5, 7.5), (16.5, 13.5)),
                Path(bulb, true),
            ]
        }
        // Extension: blocks, with one more being added, turned as it goes in. A puzzle piece read as
        // a mug when small.
        '\u{EA86}' => vec![
            Frame(3.0, 3.0, 6.5, 6.5, 2.2),
            Frame(3.0, 14.0, 6.5, 6.5, 2.2),
            Frame(14.0, 14.0, 6.5, 6.5, 2.2),
            round_closed(&[(17.25, 3.25), (20.75, 6.75), (17.25, 10.25), (13.75, 6.75)], 1.8),
        ],
        // Import: an arrow going into a box from the left
        '\u{E8B5}' => {
            let mut box_side = vec![(12.5, 3.5), (17.5, 3.5)];
            curve((17.5, 3.5), (20.5, 3.5), (20.5, 6.5), &mut box_side);
            box_side.push((20.5, 17.5));
            curve((20.5, 17.5), (20.5, 20.5), (17.5, 20.5), &mut box_side);
            box_side.push((12.5, 20.5));
            vec![Path(box_side, false), line((3.0, 12.0), (14.0, 12.0)), head((14.0, 12.0), 0.0, 4.5)]
        }
        // Update: an arrow coming down into a tray, as a download is drawn
        '\u{E896}' => {
            let mut tray = vec![(3.5, 14.5), (3.5, 17.5)];
            curve((3.5, 17.5), (3.5, 20.5), (6.5, 20.5), &mut tray);
            tray.push((17.5, 20.5));
            curve((17.5, 20.5), (20.5, 20.5), (20.5, 17.5), &mut tray);
            tray.push((20.5, 14.5));
            vec![Path(tray, false), line((12.0, 3.5), (12.0, 15.0)), head((12.0, 15.0), 90.0, 4.5)]
        }
        // Branch, for GitHub
        '\u{F110}' => {
            let mut joint = vec![(17.0, 9.0)];
            curve((17.0, 9.0), (17.0, 14.0), (7.0, 15.0), &mut joint);
            vec![Ring((7.0, 5.5), 2.5), Ring((7.0, 18.5), 2.5), Ring((17.0, 6.5), 2.5), line((7.0, 8.0), (7.0, 16.0)), Path(joint, false)]
        }
        // Open, as a link does: an arrow out of the top corner of a box
        '\u{E8A7}' => vec![
            round_open(&[(11.0, 6.0), (4.0, 6.0), (4.0, 20.0), (18.0, 20.0), (18.0, 13.0)], 3.5),
            line((11.5, 12.5), (20.0, 4.0)),
            round_open(&[(14.5, 4.0), (20.0, 4.0), (20.0, 9.5)], 1.0),
        ],
        // Hash, for a reference such as #482
        '\u{F111}' => vec![
            line((4.5, 9.0), (20.0, 9.0)),
            line((4.0, 15.0), (19.5, 15.0)),
            line((10.5, 3.5), (8.5, 20.5)),
            line((15.5, 3.5), (13.5, 20.5)),
        ],
        // Paste: the clipboard, with an arrow going into it
        '\u{F112}' => {
            let mut out = clipboard();
            out.extend([line((12.0, 10.0), (12.0, 17.5)), head((12.0, 17.5), 90.0, 3.6)]);
            out
        }
        // Person, for a username
        '\u{E77B}' => {
            let mut shoulders = vec![(5.0, 20.5)];
            curve((5.0, 20.5), (5.0, 14.0), (12.0, 14.0), &mut shoulders);
            curve((12.0, 14.0), (19.0, 14.0), (19.0, 20.5), &mut shoulders);
            vec![Ring((12.0, 7.5), 4.0), Path(shoulders, false)]
        }
        // Clock, for a code that changes with time
        '\u{E823}' => vec![Ring((12.0, 12.0), 9.0), open(&[(12.0, 7.0), (12.0, 12.0), (15.5, 14.0)])],
        // Swap: one arrow each way
        '\u{E8AB}' => vec![
            line((4.5, 8.0), (19.5, 8.0)),
            head((19.5, 8.0), 0.0, 4.0),
            line((19.5, 16.0), (4.5, 16.0)),
            head((4.5, 16.0), 180.0, 4.0),
        ],
        // Reset: Refresh turned the other way
        '\u{E7A7}' => vec![Arc((12.0, 12.5), 7.5, 270.0, 570.0), round_open(&[(14.97, 2.32), (12.0, 5.0), (14.97, 7.68)], 0.8)],
        // New window: a window with a plus in it
        '\u{E78B}' => vec![
            Frame(2.5, 4.0, 19.0, 16.0, 3.5),
            Dot((6.75, 8.25), 1.05),
            Dot((10.0, 8.25), 1.05),
            line((12.0, 11.0), (12.0, 17.0)),
            line((9.0, 14.0), (15.0, 14.0)),
        ],
        // Open with: a choice of apps
        '\u{E7AC}' => vec![
            Frame(3.5, 3.5, 7.0, 7.0, 2.4),
            Frame(13.5, 3.5, 7.0, 7.0, 2.4),
            Frame(3.5, 13.5, 7.0, 7.0, 2.4),
            Frame(13.5, 13.5, 7.0, 7.0, 2.4),
        ],
        // Text, plain: a T, as plain as the text it pastes
        '\u{E8D2}' => vec![line((5.5, 5.0), (18.5, 5.0)), line((12.0, 5.0), (12.0, 19.5))],
        // Pause
        '\u{E769}' => vec![line((8.5, 5.0), (8.5, 19.0)), line((15.5, 5.0), (15.5, 19.0))],
        // The next track and the one before: play, up against a bar
        '\u{E893}' => vec![round_closed(&[(5.5, 5.5), (15.5, 12.0), (5.5, 18.5)], 2.2), line((18.5, 6.0), (18.5, 18.0))],
        '\u{E892}' => vec![round_closed(&[(18.5, 5.5), (8.5, 12.0), (18.5, 18.5)], 2.2), line((5.5, 6.0), (5.5, 18.0))],
        // Less: the other half of Add
        '\u{E738}' => vec![line((5.0, 12.0), (19.0, 12.0))],
        // Widgets: cards of different sizes side by side
        '\u{F0E2}' => vec![Frame(3.5, 4.0, 8.5, 16.0, 2.6), Frame(14.5, 4.0, 6.0, 6.5, 2.2), Frame(14.5, 13.5, 6.0, 6.5, 2.2)],
        _ => return None,
    })
}

/// A clipboard: the board stops either side of its clip, so the two don't run together.
fn clipboard() -> Vec<Shape> {
    let mut board = vec![(8.0, 4.5), (7.5, 4.5)];
    curve((7.5, 4.5), (4.5, 4.5), (4.5, 7.5), &mut board);
    board.push((4.5, 18.5));
    curve((4.5, 18.5), (4.5, 21.5), (7.5, 21.5), &mut board);
    board.push((16.5, 21.5));
    curve((16.5, 21.5), (19.5, 21.5), (19.5, 18.5), &mut board);
    board.push((19.5, 7.5));
    curve((19.5, 7.5), (19.5, 4.5), (16.5, 4.5), &mut board);
    board.push((16.0, 4.5));
    vec![Path(board, false), Frame(8.5, 2.5, 7.0, 4.0, 1.4)]
}

/// A window, with the part of the screen it goes to filled in.
fn window_in(part: &[P]) -> Vec<Shape> {
    vec![Frame(2.5, 4.5, 19.0, 15.0, 3.5), Fill(soften(part, 1.6, true))]
}

/// The line through `points`, less the parts within `gap` of the segment from `a` to `b`, as
/// separate strokes: for one line crossing another with room either side.
fn cut_around(points: &[P], closed: bool, a: P, b: P, gap: f32) -> Vec<Shape> {
    // A point every quarter of a unit, so the cut falls where it should.
    let mut fine = Vec::new();
    let sides = if closed { points.len() } else { points.len().saturating_sub(1) };
    for k in 0..sides {
        let (p, q) = (points[k], points[(k + 1) % points.len()]);
        let steps = ((q.0 - p.0).hypot(q.1 - p.1) * 4.0).ceil().max(1.0) as usize;
        fine.extend((0..steps).map(|step| {
            let t = step as f32 / steps as f32;
            (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t)
        }));
    }
    if !closed {
        fine.extend(points.last());
    }
    let kept = |p: &P| segment_distance(*p, a, b) > gap;
    let mut runs: Vec<Vec<P>> = vec![Vec::new()];
    for p in &fine {
        match (kept(p), runs.last_mut()) {
            (true, Some(run)) => run.push(*p),
            (false, Some(run)) if !run.is_empty() => runs.push(Vec::new()),
            _ => {}
        }
    }
    // Round a closed line, the last part carries on into the first.
    if closed && runs.len() > 1 && fine.first().is_some_and(kept) && fine.last().is_some_and(kept) {
        let mut last = runs.pop().unwrap_or_default();
        last.append(&mut runs[0]);
        runs[0] = last;
    }
    runs.into_iter().filter(|run| run.len() > 1).map(|run| Path(run, false)).collect()
}

// --- The redrawn set ------------------------------------------------------------------------
//
// Three of the icon styles fill their slot rather than sitting small in it: every symbol in one
// grey, the same with one part of each in the amber of Orbit's ring, and solid shapes in each
// command's colour. They share one set of drawings. Most are the shapes above, with one of them
// named as the part to pick out and a plan for filling them in. A few are drawn again for it.

/// Whether symbols are the redrawn set wherever they show, as they are while one of those styles
/// is chosen: so the sliders that stand for settings in the list aren't a gear in a menu.
static REDRAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_redrawn(on: bool) {
    REDRAWN.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn redrawn() -> bool {
    REDRAWN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Which part of a symbol of the redrawn set to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cut {
    /// All of it in line, for one ink.
    Whole,
    /// All but the one part that's picked out.
    Rest,
    /// Only the part that's picked out, for another ink over the rest.
    Point,
    /// Filled in, with its details cut out of it.
    Solid,
}

/// One step in drawing a symbol of the redrawn set. They're taken in order.
enum Step {
    /// A shape as the lines above draw it: an outline stroked, a dot or a fill filled.
    Line(Shape),
    /// The same, as the part that's picked out.
    Hot(Shape),
    /// What a shape encloses, filled, and that much bigger all round.
    Area(Shape, f32),
    /// The same, as the part that's picked out.
    HotArea(Shape, f32),
    /// A stroke this wide along a shape.
    Stroke(Shape, f32),
    /// Takes what a shape encloses, and that much more all round, out of everything so far.
    Clear(Shape, f32),
    /// Takes a stroke this wide along a shape out of everything so far.
    Notch(Shape, f32),
}

use Step::{Area, Clear, Hot, HotArea, Line, Notch, Stroke};

/// How wide a detail cut out of a solid shape is, and a stroke standing beside one.
const NOTCH: f32 = 1.9;
const BESIDE: f32 = 2.4;
/// How wide the strokes are of a symbol that has nothing to fill in.
const HEAVY: f32 = 2.7;
/// How much bigger a solid shape is than its outline, so it ends where the outline's stroke did.
const GROWN: f32 = 0.5;

/// An arc of a circle from `a` to `b`, as an SVG path's arcs go, as the points after `a`.
fn arc_to(a: P, b: P, radius: f32, large: bool, clockwise: bool, into: &mut Vec<P>) {
    let half = ((a.0 - b.0) / 2.0, (a.1 - b.1) / 2.0);
    let reach = half.0.hypot(half.1).max(0.001);
    let radius = radius.max(reach);
    let lift = (radius * radius - reach * reach).max(0.0).sqrt() / reach * if large != clockwise { 1.0 } else { -1.0 };
    let center = ((a.0 + b.0) / 2.0 + lift * half.1, (a.1 + b.1) / 2.0 - lift * half.0);
    let from = (a.1 - center.1).atan2(a.0 - center.0);
    let mut sweep = (b.1 - center.1).atan2(b.0 - center.0) - from;
    if clockwise && sweep < 0.0 {
        sweep += std::f32::consts::TAU;
    } else if !clockwise && sweep > 0.0 {
        sweep -= std::f32::consts::TAU;
    }
    let steps = (sweep.abs() / 0.2).ceil().max(1.0) as usize;
    for step in 1..=steps {
        let angle = from + sweep * step as f32 / steps as f32;
        into.push((center.0 + radius * angle.cos(), center.1 + radius * angle.sin()));
    }
}

/// A curve from `a` to `b` pulled towards two points on the way, as the points after `a`.
fn bend(a: P, first: P, second: P, b: P, into: &mut Vec<P>) {
    for step in 1..=12 {
        let t = step as f32 / 12.0;
        let u = 1.0 - t;
        let (wa, w1, w2, wb) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        into.push((wa * a.0 + w1 * first.0 + w2 * second.0 + wb * b.0, wa * a.1 + w1 * first.1 + w2 * second.1 + wb * b.1));
    }
}

/// A cloud: a flat bottom from `left` to `right` at `floor`, and three humps over it.
fn cloud(start: P, humps: [(P, f32); 3]) -> Shape {
    let mut points = vec![start];
    let mut at = start;
    for (to, radius) in humps {
        arc_to(at, to, radius, false, true, &mut points);
        at = to;
    }
    Path(points, true)
}

/// A drop, from its point at `top` round a belly of this radius centred at `middle`.
fn drop_shape(top: P, middle: P, radius: f32) -> Shape {
    let (left, right) = ((middle.0 - radius, middle.1), (middle.0 + radius, middle.1));
    let rise = middle.1 - top.1;
    let mut points = vec![top];
    bend(top, (top.0 - radius * 0.43, top.1 + rise * 0.29), (left.0, left.1 - rise * 0.355), left, &mut points);
    arc_to(left, right, radius, false, false, &mut points);
    bend(right, (right.0, right.1 - rise * 0.355), (top.0 + radius * 0.43, top.1 + rise * 0.29), top, &mut points);
    Path(points, true)
}

/// The steps for a symbol in line, with its one part picked out.
fn line_steps(glyph: char) -> Option<Vec<Step>> {
    let dots = |centres: &[P], radius: f32| centres.iter().map(|&centre| Line(Dot(centre, radius))).collect::<Vec<Step>>();
    Some(match glyph {
        // Snippet: the braces, with what goes between them
        '\u{E943}' => vec![Line(brace(false)), Line(brace(true)), Hot(Dot((12.0, 12.0), 1.5))],
        // Clipboard: its clip is the part
        '\u{E77F}' => {
            let board = clipboard().swap_remove(0);
            vec![Line(board), Line(line((8.6, 12.4), (15.4, 12.4))), Line(line((8.6, 16.0), (12.8, 16.0))), HotArea(Frame(8.6, 2.4, 6.8, 4.6, 1.8), 0.0)]
        }
        // Paste: the arrow going into it
        '\u{F112}' => {
            let mut parts = clipboard();
            let clip = parts.pop()?;
            let board = parts.pop()?;
            vec![Line(board), Line(clip), Hot(line((12.0, 10.0), (12.0, 17.5))), Hot(head((12.0, 17.5), 90.0, 3.6))]
        }
        // Calculator: six keys, now that there's room for them, and the last is the part
        '\u{E8EF}' => {
            let mut out = vec![Line(Frame(5.0, 3.0, 14.0, 18.0, 3.2)), Line(line((8.6, 7.6), (15.4, 7.6)))];
            out.extend(dots(&[(8.8, 12.2), (12.0, 12.2), (15.2, 12.2), (8.8, 16.2), (12.0, 16.2)], 1.05));
            out.push(Hot(Dot((15.2, 16.2), 1.5)));
            out
        }
        // Weather: the sun going behind a cloud
        '\u{E706}' => {
            let cloud = cloud((6.5, 19.5), [((6.0, 12.35), 3.6), ((15.4, 11.0), 5.0), ((15.5, 19.5), 4.25)]);
            vec![HotArea(Dot((16.4, 7.4), 3.3), 0.0), Clear(cloud.clone(), 0.9), Line(cloud)]
        }
        // Speed: a dial, and its needle
        '\u{EC4A}' => vec![Line(Arc((12.0, 13.5), 8.5, 150.0, 390.0)), Hot(line((12.0, 13.5), (15.7, 9.2))), Hot(Dot((12.0, 13.5), 1.5))],
        // Colour: a drop of it, with the light on it
        '\u{F10F}' => vec![Line(drop_shape((12.0, 3.2), (12.0, 14.2), 6.0)), Hot(Arc((12.0, 14.8), 2.8, 90.0, 180.0))],
        // Settings: three sliders, one of them the part
        '\u{E713}' => vec![
            Line(line((4.0, 7.0), (13.5, 7.0))),
            Line(line((17.5, 7.0), (20.0, 7.0))),
            Line(line((4.0, 12.0), (7.0, 12.0))),
            Line(line((11.0, 12.0), (20.0, 12.0))),
            Line(line((4.0, 17.0), (12.5, 17.0))),
            Line(line((16.5, 17.0), (20.0, 17.0))),
            Line(Ring((15.5, 7.0), 2.0)),
            Line(Ring((14.5, 17.0), 2.0)),
            Hot(Ring((9.0, 12.0), 2.0)),
        ],
        _ => {
            let shapes = shapes(glyph)?;
            let hot = hot_parts(glyph, shapes.len());
            shapes.into_iter().enumerate().map(|(at, shape)| if hot.contains(&at) { Hot(shape) } else { Line(shape) }).collect()
        }
    })
}

/// Which of a symbol's shapes is the one part picked out: the needle, the cursor, the space bar.
/// Usually the last drawn. A symbol that's all one stroke has none, nor has an arrow or a tick.
fn hot_parts(glyph: char, count: usize) -> Vec<usize> {
    match glyph {
        '\u{E74D}' | '\u{E77B}' => vec![0],
        '\u{E70B}' | '\u{E825}' | '\u{EB9F}' | '\u{F10E}' | '\u{E7AC}' => vec![1],
        '\u{F110}' => vec![2],
        '\u{E7FC}' => vec![3],
        '\u{F113}' => vec![4],
        '\u{E711}' | '\u{E8B5}' | '\u{E896}' | '\u{E8A7}' => vec![1, 2],
        '\u{E8D7}' | '\u{E8AB}' => vec![2, 3],
        '\u{F108}' | '\u{E78B}' => vec![3, 4],
        '\u{E710}' | '\u{E72B}' | '\u{E72A}' | '\u{E735}' | '\u{E74A}' | '\u{E74B}' | '\u{E751}' | '\u{F111}' | '\u{E8D2}' | '\u{E769}' => Vec::new(),
        _ if count > 1 => vec![count - 1],
        _ => Vec::new(),
    }
}

/// The steps for a symbol filled in.
fn solid_steps(glyph: char) -> Option<Vec<Step>> {
    let holes = |centres: &[P], radius: f32| centres.iter().map(|&centre| Clear(Dot(centre, radius), 0.0)).collect::<Vec<Step>>();
    Some(match glyph {
        '\u{E943}' => vec![Stroke(brace(false), HEAVY), Stroke(brace(true), HEAVY), Line(Dot((12.0, 12.0), 1.8))],
        '\u{E77F}' | '\u{F112}' => {
            let clip = Frame(8.0, 1.8, 8.0, 5.4, 2.2);
            let mut out = vec![Area(Frame(4.5, 4.0, 15.0, 17.5, 3.6), 0.0), Clear(clip.clone(), 0.8), Area(clip, 0.0)];
            if glyph == '\u{F112}' {
                out.extend([Notch(line((12.0, 10.6), (12.0, 17.6)), NOTCH), Notch(head((12.0, 17.6), 90.0, 3.4), NOTCH)]);
            } else {
                out.extend([Notch(line((8.6, 12.6), (15.4, 12.6)), NOTCH), Notch(line((8.6, 16.2), (12.8, 16.2)), NOTCH)]);
            }
            out
        }
        '\u{E8EF}' => {
            let mut out = vec![Area(Frame(4.5, 2.5, 15.0, 19.0, 3.6), 0.0), Clear(Frame(7.8, 5.8, 8.4, 3.6, 1.2), 0.0)];
            out.extend(holes(&[(8.8, 13.0), (12.0, 13.0), (15.2, 13.0), (8.8, 17.0), (12.0, 17.0), (15.2, 17.0)], 1.2));
            out
        }
        '\u{E706}' => {
            let cloud = cloud((6.3, 20.0), [((5.5, 12.1), 4.0), ((15.5, 10.5), 5.4), ((15.6, 20.0), 4.7)]);
            vec![Area(Dot((16.6, 7.2), 3.9), 0.0), Clear(cloud.clone(), 0.8), Area(cloud, 0.0)]
        }
        '\u{EC4A}' => {
            let mut dome = vec![(2.8, 15.2)];
            arc_to((2.8, 15.2), (21.2, 15.2), 9.2, false, true, &mut dome);
            dome.push((21.2, 16.8));
            arc_to((21.2, 16.8), (19.2, 18.8), 2.0, false, true, &mut dome);
            dome.push((4.8, 18.8));
            arc_to((4.8, 18.8), (2.8, 16.8), 2.0, false, true, &mut dome);
            vec![Area(Path(dome, true), 0.0), Notch(line((12.0, 15.0), (15.8, 10.2)), NOTCH), Clear(Dot((12.0, 15.0), 1.5), 0.0)]
        }
        '\u{F10F}' => vec![Area(drop_shape((12.0, 2.4), (12.0, 14.2), 6.6), 0.0), Notch(Arc((12.0, 14.8), 3.0, 90.0, 180.0), NOTCH)],
        '\u{E713}' => {
            let mut out: Vec<Step> = [7.0, 12.0, 17.0].iter().map(|&y| Stroke(line((4.0, y), (20.0, y)), 2.2)).collect();
            for knob in [(15.5, 7.0), (9.0, 12.0), (14.5, 17.0)] {
                out.extend([Clear(Dot(knob, 2.9), 0.75), Area(Dot(knob, 2.9), 0.0)]);
            }
            out
        }
        // A filled star is its outline filled, not that with its middle cut out again.
        '\u{E735}' => vec![Area(Path(soften(&star(), 2.0, true), true), 0.3)],
        // A person: the head, and the shoulders closed along the bottom.
        '\u{E77B}' => {
            let mut parts = shapes(glyph)?;
            let (shoulders, head) = (parts.pop()?, parts.pop()?);
            vec![Area(head, GROWN), Area(shoulders, GROWN)]
        }
        _ => {
            let shapes = shapes(glyph)?;
            if heavy_when_solid(glyph, &shapes) { shapes.into_iter().map(|shape| Stroke(shape, HEAVY)).collect() } else { filled_in(shapes) }
        }
    })
}

/// Whether a shape is an outline that goes all the way round something.
fn closed(shape: &Shape) -> bool {
    matches!(shape, Frame(..) | Ring(..) | Moon(..) | Path(_, true))
}

/// Symbols with nothing to fill in, whose strokes get heavier instead: those that don't start
/// with an outline, and a few that would lose what they are if it were filled, such as the search
/// glass and the star that isn't a favourite yet.
fn heavy_when_solid(glyph: char, shapes: &[Shape]) -> bool {
    matches!(glyph, '\u{E721}' | '\u{E734}' | '\u{F109}' | '\u{E8D7}') || !shapes.first().is_some_and(closed)
}

/// How far `p` is outside what a shape encloses. Negative is inside.
fn outside(shape: &Shape, p: P) -> f32 {
    match shape {
        Path(points, _) | Fill(points) => {
            let distance = path_distance(p, points, true);
            if inside(p, points) { -distance } else { distance }
        }
        Arc(center, radius, ..) | Ring(center, radius) | Dot(center, radius) => length(p, *center) - radius,
        Frame(x, y, w, h, r) => crate::gfx::round_rect_distance(p.0 - x, p.1 - y, *w, *h, *r),
        Moon(center, radius, bite, bite_radius) => (length(p, *center) - radius).max(bite_radius - length(p, *bite)),
    }
}

/// A few points along a shape, for telling whether it lies inside another.
fn probes(shape: &Shape) -> Vec<P> {
    match shape {
        Path(points, _) | Fill(points) => points.clone(),
        Arc(center, radius, from, to) => [*from, (from + to) / 2.0, *to].iter().map(|&degrees| at(*center, *radius, degrees)).collect(),
        Ring(center, radius) | Moon(center, radius, ..) => (0..4).map(|k| at(*center, *radius, k as f32 * 90.0)).collect(),
        Dot(center, _) => vec![*center],
        Frame(x, y, w, h, _) => vec![(x + w / 2.0, *y), (x + w, y + h / 2.0), (x + w / 2.0, y + h), (*x, y + h / 2.0)],
    }
}

/// Roughly how much a closed shape encloses, in square units.
fn extent(shape: &Shape) -> f32 {
    match shape {
        Frame(_, _, w, h, _) => w * h,
        Ring(_, radius) | Moon(_, radius, ..) | Dot(_, radius) | Arc(_, radius, ..) => std::f32::consts::PI * radius * radius,
        Path(points, _) | Fill(points) => {
            let mut twice = 0.0;
            for at in 0..points.len() {
                let (a, b) = (points[at], points[(at + 1) % points.len()]);
                twice += a.0 * b.1 - b.0 * a.1;
            }
            twice.abs() / 2.0
        }
    }
}

/// Fills a symbol's lines in. Each outline that isn't inside another becomes a solid shape. What's
/// drawn inside one is cut out of it: dots and small shapes as holes, lines as notches. What's
/// beside them stays a stroke, a little heavier.
fn filled_in(shapes: Vec<Shape>) -> Vec<Step> {
    let within = |shape: &Shape, body: &Shape| probes(shape).iter().all(|&p| outside(body, p) < 0.6);
    let bodies: Vec<usize> = (0..shapes.len())
        .filter(|&at| closed(&shapes[at]) && !(0..shapes.len()).any(|other| other != at && closed(&shapes[other]) && within(&shapes[at], &shapes[other]) && !within(&shapes[other], &shapes[at])))
        .collect();
    let mut out: Vec<Step> = bodies.iter().map(|&at| Area(shapes[at].clone(), GROWN)).collect();
    let mut beside = Vec::new();
    for (at, shape) in shapes.iter().enumerate() {
        if bodies.contains(&at) {
            continue;
        }
        let held = bodies.iter().any(|&body| within(shape, &shapes[body]));
        match (held, shape) {
            (true, Dot(..)) => out.push(Clear(shape.clone(), 0.15)),
            (true, Fill(..)) => out.push(Clear(shape.clone(), 0.0)),
            (true, _) if closed(shape) && extent(shape) < 45.0 => out.push(Clear(shape.clone(), 0.0)),
            (true, _) => out.push(Notch(shape.clone(), NOTCH)),
            (false, Dot(..) | Fill(..)) => beside.push(Line(shape.clone())),
            (false, _) => beside.push(Stroke(shape.clone(), BESIDE)),
        }
    }
    out.extend(beside);
    out
}

/// Whether Orbit draws this symbol itself.
#[cfg(test)]
fn has(glyph: char) -> bool {
    shapes(glyph).is_some()
}

fn segment_distance(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    let (x, y) = (a.0 + t * dx - p.0, a.1 + t * dy - p.1);
    (x * x + y * y).sqrt()
}

fn path_distance(p: P, points: &[P], closed: bool) -> f32 {
    let mut best = f32::MAX;
    for pair in points.windows(2) {
        best = best.min(segment_distance(p, pair[0], pair[1]));
    }
    if closed && points.len() > 2 {
        best = best.min(segment_distance(p, points[points.len() - 1], points[0]));
    }
    best
}

fn inside(p: P, points: &[P]) -> bool {
    let mut odd = false;
    let mut last = points[points.len() - 1];
    for &point in points {
        if (point.1 > p.1) != (last.1 > p.1) && p.0 < (last.0 - point.0) * (p.1 - point.1) / (last.1 - point.1) + point.0 {
            odd = !odd;
        }
        last = point;
    }
    odd
}

fn length(p: P, center: P) -> f32 {
    ((p.0 - center.0).powi(2) + (p.1 - center.1).powi(2)).sqrt()
}

/// How much of the pixel at `p` a shape covers, with `half` the half width of a stroke and `unit`
/// the size of one grid unit in pixels.
fn coverage_of(shape: &Shape, p: P, half: f32, unit: f32) -> f32 {
    let stroke = |distance: f32| ((half - distance) * unit + 0.5).clamp(0.0, 1.0);
    let fill = |signed: f32| (0.5 - signed * unit).clamp(0.0, 1.0);
    match shape {
        Path(points, closed) => stroke(path_distance(p, points, *closed)),
        Arc(center, radius, from, to) => {
            let angle = (p.1 - center.1).atan2(p.0 - center.0).to_degrees();
            let distance = if (angle - from).rem_euclid(360.0) <= to - from {
                (length(p, *center) - radius).abs()
            } else {
                length(p, at(*center, *radius, *from)).min(length(p, at(*center, *radius, *to)))
            };
            stroke(distance)
        }
        Ring(center, radius) => stroke((length(p, *center) - radius).abs()),
        Dot(center, radius) => fill(length(p, *center) - radius),
        Frame(x, y, w, h, r) => stroke(crate::gfx::round_rect_distance(p.0 - x, p.1 - y, *w, *h, *r).abs()),
        Fill(points) => {
            let distance = path_distance(p, points, true);
            fill(if inside(p, points) { -distance } else { distance })
        }
        Moon(center, radius, bite, bite_radius) => stroke((length(p, *center) - radius).max(bite_radius - length(p, *bite)).abs()),
    }
}

/// Draws `glyph` in `ink`, `size` pixels square, placed in `rect` as text would be. `heavy` is for
/// a symbol on a coloured tile. Returns false, having drawn nothing, for a symbol Orbit doesn't
/// draw itself.
pub fn draw(buffer: &Backbuffer, glyph: char, size: f32, heavy: bool, ink: Rgb, rect: RECT, align: crate::text::Align) -> bool {
    draw_turned(buffer, glyph, size, heavy, 0.0, ink, rect, align)
}

/// Draws `glyph` as [`draw`] does, turned clockwise about its middle by `degrees`, such as a
/// chevron that turns as what it opens slides out.
#[allow(clippy::too_many_arguments)]
pub fn draw_turned(buffer: &Backbuffer, glyph: char, size: f32, heavy: bool, degrees: f32, ink: Rgb, rect: RECT, align: crate::text::Align) -> bool {
    // The grid leaves room around each symbol, as the icon font does, but a little less.
    let size = size * 1.12;
    let left = match align {
        crate::text::Align::Left => rect.left as f32,
        crate::text::Align::Right => rect.right as f32 - size,
        crate::text::Align::Center => (rect.left + rect.right) as f32 / 2.0 - size / 2.0,
    };
    let top = (rect.top + rect.bottom) as f32 / 2.0 - size / 2.0;
    // With the redrawn set chosen, it's that set's drawing here too, at this size and weight.
    let weight = if heavy { Weight::Heavy } else { Weight::Light };
    place(buffer, glyph, size, weight, degrees, redrawn().then_some(Cut::Whole), ink, left, top)
}

/// Draws one cut of `glyph` from the redrawn set, `size` pixels square, in the middle of `rect`.
/// The grid's own margins are all the room it leaves, so a symbol fills the slot it's given.
/// Returns false, having drawn nothing, for a symbol Orbit doesn't draw itself.
pub fn draw_cut(buffer: &Backbuffer, glyph: char, size: f32, cut: Cut, ink: Rgb, rect: RECT) -> bool {
    let left = (rect.left + rect.right) as f32 / 2.0 - size / 2.0;
    let top = (rect.top + rect.bottom) as f32 / 2.0 - size / 2.0;
    place(buffer, glyph, size, Weight::Slot, 0.0, Some(cut), ink, left, top)
}

/// How wide a symbol's strokes are.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Weight {
    Light,
    /// For a symbol on a coloured tile.
    Heavy,
    /// For a symbol that fills its slot.
    Slot,
}

/// Blends a symbol in with its top left corner at `left`, `top`. With no cut, it's the first
/// drawing of it, all in line.
#[allow(clippy::too_many_arguments)]
fn place(buffer: &Backbuffer, glyph: char, size: f32, weight: Weight, degrees: f32, cut: Option<Cut>, ink: Rgb, left: f32, top: f32) -> bool {
    // Worked out once for each size, turn and place within a pixel, then only blended after that:
    // measuring every pixel's distance from every stroke took most of a frame.
    let (left_px, top_px) = (left.floor(), top.floor());
    let key = MaskKey {
        glyph,
        size: size.to_bits(),
        weight,
        cut,
        degrees: degrees.to_bits(),
        offset: (((left - left_px) * 64.0) as u8, ((top - top_px) * 64.0) as u8),
    };
    MASKS.with(|masks| {
        let mut masks = masks.borrow_mut();
        if !masks.contains_key(&key) {
            let Some(mask) = rasterize(glyph, size, weight, degrees, cut, left - left_px, top - top_px) else { return false };
            if masks.len() >= MASKS_MOST {
                masks.clear();
            }
            masks.insert(key, (mask, 0));
        }
        let Some((mask, opening)) = masks.get_mut(&key) else { return false };
        *opening = crate::text::mark_opening(*opening);
        blend_mask(buffer, mask, left_px as i32, top_px as i32, ink);
        true
    })
}

/// What makes one drawing of a symbol different from another.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MaskKey {
    glyph: char,
    size: u32,
    weight: Weight,
    cut: Option<Cut>,
    degrees: u32,
    /// Where it starts within its first pixel, in 64ths.
    offset: (u8, u8),
}

/// How much of each pixel a symbol covers, from `x`, `y` relative to the pixel it starts in.
struct Mask {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    coverage: Vec<u8>,
}

/// Enough for every symbol on screen at a few sizes. A mask is a few hundred bytes.
const MASKS_MOST: usize = 384;

thread_local! {
    /// Each with the last opening of the launcher that drew it. See `text::opening_began`.
    static MASKS: std::cell::RefCell<std::collections::HashMap<MaskKey, (Mask, u32)>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Lets go of the symbols worked out so far, as when memory is short.
pub fn forget_masks() {
    MASKS.with(|masks| *masks.borrow_mut() = std::collections::HashMap::new());
}

/// Lets go of the symbols the next opening of the launcher isn't likely to draw.
pub fn keep_opening() {
    let last = crate::text::last_opening();
    MASKS.with(|masks| {
        let mut masks = masks.borrow_mut();
        masks.retain(|_, (_, opening)| last != 0 && *opening == last);
        masks.shrink_to_fit();
    });
}

/// Measures how much of each pixel the symbol covers, starting `fx`, `fy` into its first pixel.
fn rasterize(glyph: char, size: f32, weight: Weight, degrees: f32, cut: Option<Cut>, fx: f32, fy: f32) -> Option<Mask> {
    let steps: Vec<Step> = match cut {
        None => shapes(glyph)?.into_iter().map(Line).collect(),
        Some(Cut::Solid) => solid_steps(glyph)?,
        Some(_) => line_steps(glyph)?,
    };
    // Each pixel is turned back the other way to find where it falls on the grid.
    let (sin, cos) = (-degrees).to_radians().sin_cos();
    let turn = |p: P| {
        if degrees == 0.0 {
            return p;
        }
        let (x, y) = (p.0 - 12.0, p.1 - 12.0);
        (12.0 + x * cos - y * sin, 12.0 + x * sin + y * cos)
    };
    let unit = size / 24.0;
    // Strokes 2 units wide, or 2.4 on a tile, but never under a pixel and a quarter, or a pixel and
    // a half on a tile, so that small ones don't go thin. A symbol that fills its slot is bigger,
    // so its strokes are 1.8 units, which is about as wide on the screen.
    let width = match weight {
        Weight::Light => (2.0f32).max(1.25 / unit),
        Weight::Heavy => (2.4f32).max(1.5 / unit),
        Weight::Slot => (1.8f32).max(1.4 / unit),
    };
    let half = width / 2.0;
    // A stroke or a notch of a width of its own, which doesn't go thin either.
    let own = |wide: f32| wide.max(1.25 / unit) / 2.0;
    let area = |signed: f32| (0.5 - signed * unit).clamp(0.0, 1.0);
    // Room for the heaviest stroke and for a solid shape grown past its outline.
    let reach = (half.max(HEAVY / 2.0) + GROWN) * unit + 1.0;
    let (x0, x1) = ((fx - reach).floor() as i32, (fx + size + reach).ceil() as i32);
    let (y0, y1) = ((fy - reach).floor() as i32, (fy + size + reach).ceil() as i32);
    let (w, h) = ((x1 - x0).max(0), (y1 - y0).max(0));
    let mut coverage = vec![0u8; (w * h) as usize];
    for py in y0..y1 {
        for px in x0..x1 {
            let p = turn(((px as f32 + 0.5 - fx) / unit, (py as f32 + 0.5 - fy) / unit));
            // What's drawn, and apart from it, the one part that's picked out.
            let (mut rest, mut point) = (0.0f32, 0.0f32);
            for step in &steps {
                match step {
                    Line(shape) => rest = rest.max(coverage_of(shape, p, half, unit)),
                    Hot(shape) => point = point.max(coverage_of(shape, p, half, unit)),
                    Area(shape, grown) => rest = rest.max(area(outside(shape, p) - grown)),
                    HotArea(shape, grown) => point = point.max(area(outside(shape, p) - grown)),
                    Stroke(shape, wide) => rest = rest.max(coverage_of(shape, p, own(*wide), unit)),
                    Clear(shape, grown) => {
                        let left = 1.0 - area(outside(shape, p) - grown);
                        (rest, point) = (rest.min(left), point.min(left));
                    }
                    Notch(shape, wide) => {
                        let left = 1.0 - coverage_of(shape, p, own(*wide), unit);
                        (rest, point) = (rest.min(left), point.min(left));
                    }
                }
            }
            let amount = match cut {
                Some(Cut::Rest) => rest,
                Some(Cut::Point) => point,
                _ => rest.max(point),
            };
            coverage[((py - y0) * w + (px - x0)) as usize] = (amount * 255.0).round() as u8;
        }
    }
    Some(Mask { x: x0, y: y0, width: w, height: h, coverage })
}

/// Blends `ink` into the buffer by the mask, with its first pixel at `left`, `top`.
fn blend_mask(buffer: &Backbuffer, mask: &Mask, left: i32, top: i32, ink: Rgb) {
    let (bits, width_px, height_px) = buffer.raw();
    let (x0, y0) = (left + mask.x, top + mask.y);
    for row in 0..mask.height {
        let py = y0 + row;
        if py < 0 || py >= height_px {
            continue;
        }
        let line = &mask.coverage[(row * mask.width) as usize..((row + 1) * mask.width) as usize];
        for (column, &amount) in line.iter().enumerate() {
            let px = x0 + column as i32;
            if amount == 0 || px < 0 || px >= width_px {
                continue;
            }
            // Safety: (px, py) is inside the buffer, which `raw` describes.
            unsafe {
                let pixel = bits.add((py * width_px + px) as usize);
                *pixel = blend_coverage(*pixel, ink, amount);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every symbol named in rows.rs.
    fn named_symbols() -> Vec<(&'static str, char)> {
        include_str!("rows.rs")
            .lines()
            .filter_map(|line| {
                let (name, value) = line.trim().strip_prefix("pub const GLYPH_")?.split_once(": char = '\\u{")?;
                Some((name, char::from_u32(u32::from_str_radix(value.split('}').next()?, 16).ok()?)?))
            })
            .collect()
    }

    /// Those, and the ones named only where they're used.
    const UNNAMED: [char; 7] = ['\u{E72E}', '\u{E708}', '\u{E751}', '\u{E74A}', '\u{E74B}', '\u{E72A}', '\u{E8A5}'];

    #[test]
    fn every_symbol_orbit_uses_is_drawn() {
        // So a new one can't quietly come from the thin icon font.
        let named = named_symbols();
        assert!(named.len() > 50, "found {}", named.len());
        for (name, glyph) in named {
            assert!(has(glyph), "GLYPH_{name} ({:X}) isn't drawn", glyph as u32);
        }
        for glyph in UNNAMED {
            assert!(has(glyph), "{:X}", glyph as u32);
        }
    }

    #[test]
    fn every_symbol_is_drawn_in_the_styles_that_fill_their_place() {
        let ink = crate::gfx::Rgb(230, 230, 236);
        let drawn = |glyph: char, cut: Cut| {
            let buffer = crate::gfx::Backbuffer::new(40, 40).unwrap();
            assert!(draw_cut(&buffer, glyph, 24.0, cut, ink, RECT { left: 8, top: 8, right: 32, bottom: 32 }), "{:X} {cut:?}", glyph as u32);
            buffer.snapshot().iter().filter(|&&pixel| pixel != 0).count()
        };
        for glyph in named_symbols().into_iter().map(|each| each.1).chain(UNNAMED) {
            let (whole, rest, point, solid) = (drawn(glyph, Cut::Whole), drawn(glyph, Cut::Rest), drawn(glyph, Cut::Point), drawn(glyph, Cut::Solid));
            assert!(whole > 20 && solid > 20, "{:X}: {whole} in line, {solid} solid", glyph as u32);
            // The part picked out is never all of a symbol, and with it the rest makes the whole.
            assert!(rest > 20 && rest + point >= whole, "{:X}: {rest} and {point} of {whole}", glyph as u32);
        }
        forget_masks();
    }

    /// Draws the symbols named in ORBIT_SYMBOLS (as hex code points, comma separated) to the raw
    /// file named in ORBIT_SYMBOL_SHEET: each large, with the size the menus use under it.
    #[test]
    #[ignore = "writes a picture for looking at"]
    fn symbol_sheet() {
        let (Ok(out), Ok(list)) = (std::env::var("ORBIT_SYMBOL_SHEET"), std::env::var("ORBIT_SYMBOLS")) else { return };
        let glyphs: Vec<char> = list.split(',').filter_map(|hex| char::from_u32(u32::from_str_radix(hex.trim(), 16).ok()?)).collect();
        let (columns, cell_w, cell_h) = (10, 76, 100);
        let lines = glyphs.len().div_ceil(columns) as i32;
        let mut sheet = crate::gfx::Backbuffer::new(columns as i32 * cell_w, lines * cell_h).unwrap();
        sheet.fill(crate::gfx::Rgb(36, 36, 40));
        let ink = crate::gfx::Rgb(205, 205, 212);
        for (at, glyph) in glyphs.iter().enumerate() {
            let (x, y) = ((at % columns) as i32 * cell_w, (at / columns) as i32 * cell_h);
            let big = RECT { left: x, top: y + 8, right: x + cell_w, bottom: y + 64 };
            assert!(draw(&sheet, *glyph, 48.0, false, ink, big, crate::text::Align::Center), "{:X}", *glyph as u32);
            let small = RECT { left: x, top: y + 70, right: x + cell_w, bottom: y + 94 };
            draw(&sheet, *glyph, 15.0, false, ink, small, crate::text::Align::Center);
        }
        sheet.write_raw(std::path::Path::new(&out)).unwrap();
    }

    /// Every symbol Orbit names, in each way it's drawn, to the raw file named in
    /// ORBIT_STYLE_SHEET: the first set, then the set that fills its place in one grey, with its
    /// one part in amber, and solid in the command's colour. Each large, with the size the list
    /// uses under it. ORBIT_STYLE_SHEET_LIGHT draws it on the light theme's background.
    #[test]
    #[ignore = "writes a picture for looking at"]
    fn style_sheet() {
        use crate::gfx::Rgb;
        let Ok(out) = std::env::var("ORBIT_STYLE_SHEET") else { return };
        let light = std::env::var("ORBIT_STYLE_SHEET_LIGHT").is_ok();
        let mut named = named_symbols();
        named.extend([("lock", '\u{E72E}'), ("sleep", '\u{E708}'), ("return", '\u{E751}'), ("up", '\u{E74A}'), ("down", '\u{E74B}'), ("forward", '\u{E72A}'), ("file", '\u{E8A5}'), ("power", '\u{E7E8}')]);
        named.dedup_by_key(|each| each.1);
        let mut seen = Vec::new();
        named.retain(|each| !seen.contains(&each.1) && { seen.push(each.1); true });
        let (across, part, cell_w, cell_h) = (5, 56, 240, 92);
        let lines = named.len().div_ceil(across) as i32;
        let mut sheet = crate::gfx::Backbuffer::new(across as i32 * cell_w, lines * cell_h).unwrap();
        let (paper, grey, quiet, amber) = if light {
            (Rgb(250, 250, 251), Rgb(78, 78, 86), Rgb(105, 105, 114), Rgb(190, 126, 10))
        } else {
            (Rgb(20, 20, 20), Rgb(180, 180, 180), Rgb(149, 149, 149), Rgb(249, 184, 44))
        };
        sheet.fill(paper);
        for (at, (name, glyph)) in named.iter().enumerate() {
            println!("{at:>3} {name} {:X}", *glyph as u32);
            let (x, y) = ((at % across) as i32 * cell_w + 8, (at / across) as i32 * cell_h);
            let colour = crate::rows::coloured_symbol(crate::rows::tile_colors(*glyph), !light);
            for (size, top, tall) in [(48.0, y + 4, 52), (24.0, y + 60, 28)] {
                let slot = |column: i32| RECT { left: x + column * part, top, right: x + (column + 1) * part, bottom: top + tall };
                assert!(draw(&sheet, *glyph, size * 16.0 / 24.0, false, quiet, slot(0), crate::text::Align::Center), "{name}");
                assert!(draw_cut(&sheet, *glyph, size, Cut::Whole, grey, slot(1)), "{name}");
                assert!(draw_cut(&sheet, *glyph, size, Cut::Rest, quiet, slot(2)), "{name}");
                assert!(draw_cut(&sheet, *glyph, size, Cut::Point, amber, slot(2)), "{name}");
                assert!(draw_cut(&sheet, *glyph, size, Cut::Solid, colour, slot(3)), "{name}");
            }
        }
        sheet.write_raw(std::path::Path::new(&out)).unwrap();
    }

    #[test]
    fn strokes_are_solid_on_the_line_and_clear_away_from_it() {
        let shape = line((0.0, 12.0), (24.0, 12.0));
        assert_eq!(coverage_of(&shape, (12.0, 12.0), 1.0, 1.0), 1.0);
        assert_eq!(coverage_of(&shape, (12.0, 16.0), 1.0, 1.0), 0.0);
        let ring = Ring((12.0, 12.0), 9.0);
        assert_eq!(coverage_of(&ring, (21.0, 12.0), 1.0, 1.0), 1.0);
        assert_eq!(coverage_of(&ring, (12.0, 12.0), 1.0, 1.0), 0.0);
    }

    #[test]
    fn an_arc_covers_only_its_part_of_the_circle() {
        // The top half: from nine o'clock, clockwise, round to three.
        let arc = Arc((12.0, 12.0), 8.0, 180.0, 360.0);
        assert_eq!(coverage_of(&arc, (12.0, 4.0), 1.0, 1.0), 1.0);
        assert_eq!(coverage_of(&arc, (12.0, 20.0), 1.0, 1.0), 0.0);
    }

    #[test]
    fn a_symbol_is_drawn_the_same_from_the_cache() {
        let ink = crate::gfx::Rgb(230, 230, 236);
        let draw_at = |x: i32, y: i32| {
            let buffer = crate::gfx::Backbuffer::new(80, 60).unwrap();
            let rect = RECT { left: x, top: y, right: x + 25, bottom: y + 25 };
            assert!(draw(&buffer, '\u{E721}', 16.0, false, ink, rect, crate::text::Align::Center));
            buffer
        };
        forget_masks();
        let first = draw_at(10, 10);
        let again = draw_at(10, 10);
        assert_eq!(first.snapshot(), again.snapshot());
        assert!(first.snapshot().iter().any(|&pixel| pixel != 0), "something was drawn");
        // Somewhere else, it's the same picture, moved.
        let moved = draw_at(40, 21).snapshot();
        let first = first.snapshot();
        for y in 0..35 {
            for x in 0..35 {
                assert_eq!(moved[((y + 11) * 80 + x + 30) as usize], first[(y * 80 + x) as usize], "at {x},{y}");
            }
        }
        forget_masks();
    }

    #[test]
    fn a_fill_covers_its_inside() {
        let square = Fill(vec![(4.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0)]);
        assert_eq!(coverage_of(&square, (12.0, 12.0), 1.0, 1.0), 1.0);
        assert_eq!(coverage_of(&square, (2.0, 12.0), 1.0, 1.0), 0.0);
    }
}
