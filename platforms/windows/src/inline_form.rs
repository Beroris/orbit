//! Making or changing a quicklink or a snippet inside the launcher, instead of in a window of its
//! own. This is only what the form holds and how it's checked; the launcher shows it and types in
//! it with its own hidden boxes.

use orbit_core::links::{Change, ChangeKind, Field, Takes, check_link, link_params, with_changes};
use orbit_core::settings::{CustomCommand, QuickLink};
use orbit_core::snippet::{TriggerProblem, validate_trigger};
use orbit_data::{Snippet, SnippetInput};

/// What snippets can hold besides plain text, offered under the snippet's box.
pub const PLACEHOLDERS: [(&str, &str); 4] = [("Date", "{date}"), ("Time", "{time}"), ("Clipboard", "{clipboard}"), ("Cursor", "{cursor}")];

#[derive(Clone, Debug, PartialEq)]
pub enum FormKind {
    /// Empty for a new quicklink, which gets its id when it's saved.
    Link { id: String },
    /// What the form doesn't show is kept as it was.
    Snippet { id: Option<i64>, description: String, category: String, favourite: bool, enabled: bool },
}

/// What a field is for, so it's found wherever it is: a quicklink's form has a row for each blank
/// in its link, so the fields after the link move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    Name,
    /// A quicklink's link.
    Target,
    /// How what's typed into the link's blank with this name is changed. Picked from a list.
    Change(String),
    /// The number or text that change needs, in a box beside it.
    ChangeValue(String),
    OpenWith,
    Alias,
    /// A snippet's text.
    Content,
    Keyword,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    pub role: Role,
    pub label: String,
    /// Shown in the box while it's empty.
    pub hint: &'static str,
    pub value: String,
    /// Takes several lines, so Enter is a new line rather than Save.
    pub multiline: bool,
    /// Picked from a list rather than typed. `value` is what's picked and `shown` its name.
    pub choice: bool,
    pub shown: String,
    /// Sits at the end of the line above, rather than on a line of its own.
    pub beside: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlineForm {
    pub kind: FormKind,
    pub title: String,
    pub fields: Vec<FormField>,
    /// The field being typed in.
    pub at: usize,
    /// Why the last Save didn't work, and which field it's about.
    pub problem: Option<(usize, String)>,
    /// The launcher was hidden when the form was asked for, so it hides again when it's done.
    pub hide_after: bool,
    /// Waiting to hear that a snippet was saved.
    pub saving: bool,
}

fn field(role: Role, label: &str, hint: &'static str, value: String, multiline: bool) -> FormField {
    FormField { role, label: label.to_string(), hint, value, multiline, choice: false, shown: String::new(), beside: false }
}

/// What a change row says when nothing is done to what's typed.
pub const AS_TYPED: &str = "As typed";

/// The value a change row has when its blank has more than one change, written in the link.
pub const SEVERAL_CHANGES: &str = "several";

impl InlineForm {
    /// A new quicklink, possibly with some of it filled in already, or one being changed.
    pub fn link(existing: Option<QuickLink>) -> InlineForm {
        let link = existing.unwrap_or(QuickLink { id: String::new(), name: String::new(), url: String::new(), alias: String::new(), open_with: String::new() });
        let title = if link.id.is_empty() { "Create Quicklink" } else { "Edit Quicklink" };
        let mut form = InlineForm {
            kind: FormKind::Link { id: link.id },
            title: title.to_string(),
            fields: vec![
                field(Role::Name, "Name", "Weather", link.name, false),
                field(Role::Target, "Link", "A website, or a file or folder such as C:\\Projects", link.url, false),
                FormField { choice: true, ..field(Role::OpenWith, "Open with", "The usual app", link.open_with, false) },
                field(Role::Alias, "Alias", "Optional, such as w", link.alias, false),
            ],
            at: 0,
            problem: None,
            hide_after: false,
            saving: false,
        };
        form.sync_blanks();
        form
    }

    pub fn snippet(existing: Option<Snippet>) -> InlineForm {
        let title = if existing.is_some() { "Edit Snippet" } else { "Create Snippet" };
        let snippet = existing.unwrap_or(Snippet {
            id: 0,
            name: String::new(),
            trigger: String::new(),
            content: String::new(),
            description: String::new(),
            category: String::new(),
            favourite: false,
            enabled: true,
        });
        let id = (snippet.id != 0).then_some(snippet.id);
        InlineForm {
            kind: FormKind::Snippet { id, description: snippet.description, category: snippet.category, favourite: snippet.favourite, enabled: snippet.enabled },
            title: title.to_string(),
            fields: vec![
                field(Role::Name, "Name", "Email sign-off", snippet.name, false),
                field(Role::Content, "Snippet", "The text it inserts", snippet.content, true),
                field(Role::Keyword, "Keyword", "Optional, such as ;sig", snippet.trigger, false),
            ],
            at: 0,
            problem: None,
            hide_after: false,
            saving: false,
        }
    }

    /// Where the field for `role` is, if the form has one.
    pub fn find(&self, role: &Role) -> Option<usize> {
        self.fields.iter().position(|field| &field.role == role)
    }

    /// What's in the field for `role`, or nothing if the form hasn't one.
    pub fn value(&self, role: &Role) -> &str {
        self.find(role).map_or("", |at| self.fields[at].value.as_str())
    }

    /// The field being typed in or picked from.
    pub fn focused(&self) -> Option<&FormField> {
        self.fields.get(self.at)
    }

    /// Picks the app a quicklink opens with: its id and name, or empty for the usual app.
    pub fn set_open_with(&mut self, id: &str, name: &str) {
        if let Some(field) = self.find(&Role::OpenWith).map(|at| &mut self.fields[at]) {
            field.value = id.to_string();
            field.shown = name.to_string();
        }
    }

    pub fn is_link(&self) -> bool {
        matches!(self.kind, FormKind::Link { .. })
    }

    /// Makes the rows under the link match its blanks: one for each, saying how what's typed into
    /// it is changed, with a box beside it for the change's number or text when it takes one. The
    /// link says it all, so this is called whenever the link changes.
    pub fn sync_blanks(&mut self) {
        let Some(target) = self.find(&Role::Target) else { return };
        let focused = self.focused().map(|field| (field.role.clone(), field.value.clone()));
        let wrong = self.problem.as_ref().and_then(|(at, _)| self.fields.get(*at)).map(|field| field.role.clone());
        let mut rows = Vec::new();
        for param in link_params(&self.fields[target].value) {
            let name = param.name;
            let (value, shown, takes) = match param.changes.as_slice() {
                [] => (String::new(), String::new(), None),
                [one] => (one.kind.key().to_string(), one.kind.label().to_string(), (one.kind.takes() != Takes::Nothing).then(|| (one.kind.hint(), one.value.clone()))),
                several => {
                    let said: Vec<String> = several.iter().map(Change::describe).collect();
                    let mut shown = said.join(", then ");
                    if let Some(first) = shown.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    (SEVERAL_CHANGES.to_string(), shown, None)
                }
            };
            rows.push(FormField { choice: true, shown, ..field(Role::Change(name.clone()), &format!("{{{name}}}"), AS_TYPED, value, false) });
            if let Some((hint, written)) = takes {
                // The box being typed in keeps what's in it, even what the link can't hold.
                let role = Role::ChangeValue(name);
                let value = match &focused {
                    Some((focus, typed)) if *focus == role => typed.clone(),
                    _ => written,
                };
                rows.push(FormField { beside: true, ..field(role, "", hint, value, false) });
            }
        }
        self.fields.retain(|field| !matches!(field.role, Role::Change(_) | Role::ChangeValue(_)));
        let after = self.find(&Role::Target).map_or(self.fields.len(), |at| at + 1);
        self.fields.splice(after..after, rows);
        if let Some((role, _)) = focused {
            // A row that's gone takes the focus back to the link.
            self.at = self.find(&role).or_else(|| self.find(&Role::Target)).unwrap_or(0);
        }
        self.problem = self.problem.take().and_then(|(_, message)| Some((self.find(&wrong?)?, message)));
    }

    /// Sets how what's typed into blank `name` is changed: just `kind`, or nothing. A number or
    /// text the blank's change had stays for one that takes the same, so going from dropping the
    /// first 2 characters to keeping the last keeps the 2.
    pub fn set_change(&mut self, name: &str, kind: Option<ChangeKind>) {
        let Some(target) = self.find(&Role::Target) else { return };
        let url = self.fields[target].value.clone();
        let takes = kind.map(ChangeKind::takes).filter(|takes| *takes != Takes::Nothing);
        let kept = link_params(&url)
            .into_iter()
            .find(|param| param.name == name)
            .and_then(|param| param.changes.into_iter().find(|change| Some(change.kind.takes()) == takes))
            .map(|change| change.value)
            .unwrap_or_default();
        let changes: Vec<Change> = kind.map(|kind| Change::new(kind, &kept)).into_iter().collect();
        self.fields[target].value = with_changes(&url, name, &changes);
        self.forget_problem_about(&[Role::Target, Role::Change(name.to_string()), Role::ChangeValue(name.to_string())]);
        self.sync_blanks();
    }

    /// Puts what's typed beside blank `name`'s change into the link.
    pub fn set_change_value(&mut self, name: &str, typed: &str) {
        let Some(target) = self.find(&Role::Target) else { return };
        let url = self.fields[target].value.clone();
        let Some(param) = link_params(&url).into_iter().find(|param| param.name == name) else { return };
        let [change] = param.changes.as_slice() else { return };
        let change = Change::new(change.kind, typed);
        self.fields[target].value = with_changes(&url, name, &[change]);
        self.sync_blanks();
    }

    fn forget_problem_about(&mut self, roles: &[Role]) {
        let about = self.problem.as_ref().and_then(|(at, _)| self.fields.get(*at)).map(|field| &field.role);
        if about.is_some_and(|role| roles.contains(role)) {
            self.problem = None;
        }
    }

    /// The line under the fields: why Save didn't work, or else what the item will do.
    pub fn note(&self) -> String {
        if let Some((_, message)) = &self.problem {
            return message.clone();
        }
        match &self.kind {
            FormKind::Link { .. } => {
                let target = self.value(&Role::Target);
                let app = self.find(&Role::OpenWith).map_or("", |at| self.fields[at].shown.as_str());
                if orbit_core::links::is_path(target) && link_params(target).is_empty() {
                    let with = if app.is_empty() { "its usual app" } else { app };
                    format!("Opens {} with {with}.", target.trim().trim_matches('"'))
                } else {
                    let said = crate::link_form::describe_link(target, self.value(&Role::Alias));
                    if app.is_empty() || target.trim().is_empty() { said } else { format!("{said} Opens in {app}.") }
                }
            }
            FormKind::Snippet { .. } => {
                let keyword = self.value(&Role::Keyword).trim();
                if keyword.is_empty() {
                    "Find it by name in Orbit. A keyword also types it out anywhere, when expansion is on.".to_string()
                } else {
                    format!("Type {keyword} anywhere to insert it, when snippet expansion is on.")
                }
            }
        }
    }

    pub fn check_link(&self, links: &[QuickLink], commands: &[CustomCommand]) -> Result<QuickLink, (usize, String)> {
        let FormKind::Link { id } = &self.kind else { return Err((0, "This isn't a quicklink.".to_string())) };
        let link = QuickLink {
            id: id.clone(),
            name: self.value(&Role::Name).to_string(),
            url: self.value(&Role::Target).to_string(),
            alias: self.value(&Role::Alias).to_string(),
            open_with: self.value(&Role::OpenWith).to_string(),
        };
        check_link(link, links, commands).map_err(|(field, message)| {
            let target = self.find(&Role::Target).unwrap_or(0);
            let at = match field {
                Field::Name => self.find(&Role::Name),
                Field::Target => Some(target),
                Field::Alias => self.find(&Role::Alias),
                // The box for its number or text, if it has one, or else the change itself.
                Field::Change(blank) => link_params(self.value(&Role::Target))
                    .get(blank)
                    .and_then(|param| self.find(&Role::ChangeValue(param.name.clone())).or_else(|| self.find(&Role::Change(param.name.clone())))),
            };
            (at.unwrap_or(target), message)
        })
    }

    pub fn check_snippet(&self) -> Result<(Option<i64>, SnippetInput), (usize, String)> {
        let FormKind::Snippet { id, description, category, favourite, enabled } = &self.kind else {
            return Err((0, "This isn't a snippet.".to_string()));
        };
        let content_at = self.find(&Role::Content).unwrap_or(1);
        let keyword_at = self.find(&Role::Keyword).unwrap_or(2);
        let name = self.value(&Role::Name).trim().to_string();
        let content = self.value(&Role::Content).replace("\r\n", "\n");
        let trigger = self.value(&Role::Keyword).trim().to_string();
        if name.is_empty() {
            return Err((0, "Give the snippet a name.".to_string()));
        }
        if content.trim().is_empty() {
            return Err((content_at, "Add the text this snippet inserts.".to_string()));
        }
        if !trigger.is_empty() {
            if let Err(problem) = validate_trigger(&trigger) {
                let message = match problem {
                    TriggerProblem::Empty => "The keyword is empty.",
                    TriggerProblem::TooShort => "Use at least two characters for a keyword, so ordinary typing won't set it off.",
                    TriggerProblem::TooLong => "That keyword is too long.",
                    TriggerProblem::ContainsWhitespace => "Keywords can't contain spaces.",
                };
                return Err((keyword_at, message.to_string()));
            }
        }
        let input = SnippetInput {
            name,
            trigger,
            content,
            description: description.clone(),
            category: category.clone(),
            favourite: *favourite,
            enabled: *enabled,
        };
        Ok((*id, input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: &str, name: &str, url: &str, alias: &str) -> QuickLink {
        QuickLink { id: id.into(), name: name.into(), url: url.into(), alias: alias.into(), open_with: String::new() }
    }

    fn set(form: &mut InlineForm, role: Role, value: &str) {
        let at = form.find(&role).unwrap();
        form.fields[at].value = value.into();
        if role == Role::Target {
            form.sync_blanks();
        }
    }

    #[test]
    fn a_quicklink_problem_points_at_its_field() {
        let mut form = InlineForm::link(None);
        assert_eq!(form.title, "Create Quicklink");
        assert_eq!(form.check_link(&[], &[]).unwrap_err().0, 0);
        set(&mut form, Role::Name, "Weather");
        assert_eq!(form.check_link(&[], &[]).unwrap_err().0, 1);
        set(&mut form, Role::Target, "weather.example/{city}");
        set(&mut form, Role::Alias, "w");
        let taken = [link("link-x", "Wiki", "https://wiki.example", "w")];
        assert_eq!(form.check_link(&taken, &[]).unwrap_err().0, form.find(&Role::Alias).unwrap());
        let saved = form.check_link(&[], &[]).unwrap();
        assert!(saved.id.starts_with("link-"));
        assert_eq!(saved.url, "https://weather.example/{city}");
    }

    #[test]
    fn a_quicklink_can_open_a_folder_with_a_chosen_app() {
        let mut form = InlineForm::link(None);
        assert!(form.fields[form.find(&Role::OpenWith).unwrap()].choice);
        set(&mut form, Role::Name, "Orbit");
        set(&mut form, Role::Target, r#""C:\Projects\orbit""#);
        form.set_open_with("code-id", "Visual Studio Code");
        assert_eq!(form.note(), r"Opens C:\Projects\orbit with Visual Studio Code.");
        let saved = form.check_link(&[], &[]).unwrap();
        assert_eq!((saved.url.as_str(), saved.open_with.as_str()), (r"C:\Projects\orbit", "code-id"));
        form.set_open_with("", "");
        assert_eq!(form.check_link(&[], &[]).unwrap().open_with, "", "back to the usual app");
    }

    #[test]
    fn changing_a_quicklink_keeps_its_id() {
        let form = InlineForm::link(Some(link("link-w", "Weather", "https://weather.example", "w")));
        assert_eq!(form.title, "Edit Quicklink");
        let saved = form.check_link(&[link("link-w", "Weather", "https://weather.example", "w")], &[]).unwrap();
        assert_eq!(saved.id, "link-w");
    }

    #[test]
    fn each_blank_gets_a_row_for_changing_what_is_typed() {
        let mut form = InlineForm::link(Some(link("link-o", "Orders", "https://orders.example/{order}?q={query|upper}", "")));
        let roles: Vec<&Role> = form.fields.iter().map(|field| &field.role).collect();
        let change = |name: &str| Role::Change(name.to_string());
        let value = |name: &str| Role::ChangeValue(name.to_string());
        assert_eq!(roles, [&Role::Name, &Role::Target, &change("order"), &change("query"), &Role::OpenWith, &Role::Alias]);
        let order = &form.fields[2];
        assert_eq!((order.label.as_str(), order.shown.as_str(), order.choice), ("{order}", "", true), "as typed");
        assert_eq!(form.fields[3].shown, "Uppercase");

        // Picking a change that takes a number puts a box for it beside the change.
        form.at = 2;
        form.set_change("order", Some(ChangeKind::DropFirst));
        assert_eq!(form.value(&Role::Target), "https://orders.example/{order|drop-first}?q={query|upper}");
        let at = form.find(&value("order")).unwrap();
        assert!(form.fields[at].beside && form.fields[at].value.is_empty());
        assert_eq!(form.at, 2, "the change keeps the focus");
        assert!(form.check_link(&[], &[]).unwrap_err().0 == at, "the box for the number is what's wrong");

        form.at = at;
        form.fields[at].value = "2".into();
        form.set_change_value("order", "2");
        assert_eq!(form.value(&Role::Target), "https://orders.example/{order|drop-first:2}?q={query|upper}");
        assert_eq!(form.at, at);
        assert!(form.note().contains("For order, it drops the first 2 characters."), "{}", form.note());
        assert!(form.check_link(&[], &[]).is_ok());

        // Another change that takes a number keeps it.
        form.at = 2;
        form.set_change("order", Some(ChangeKind::KeepLast));
        assert_eq!(form.value(&Role::Target), "https://orders.example/{order|keep-last:2}?q={query|upper}");

        // Back to as typed, and the box goes.
        form.at = 2;
        form.set_change("order", None);
        assert_eq!(form.value(&Role::Target), "https://orders.example/{order}?q={query|upper}");
        assert_eq!(form.find(&value("order")), None);

        // Taking a blank out of the link takes its row away, and the focus goes back to the link.
        form.at = 3;
        set(&mut form, Role::Target, "https://orders.example/{order}");
        assert_eq!(form.find(&change("query")), None);
        assert_eq!(form.at, 1);
    }

    #[test]
    fn several_changes_are_said_in_words() {
        let form = InlineForm::link(Some(link("", "Orders", "https://orders.example/{order|digits|drop-first:2}", "")));
        let row = &form.fields[form.find(&Role::Change("order".into())).unwrap()];
        assert_eq!((row.value.as_str(), row.shown.as_str()), (SEVERAL_CHANGES, "Keeps only the digits, then drops the first 2 characters"));
    }

    #[test]
    fn a_snippet_keeps_what_the_form_does_not_show() {
        let snippet = Snippet {
            id: 7,
            name: "Sig".into(),
            trigger: ";sig".into(),
            content: "Best,\nMe".into(),
            description: "Signs off".into(),
            category: "Mail".into(),
            favourite: true,
            enabled: false,
        };
        let mut form = InlineForm::snippet(Some(snippet));
        assert_eq!(form.title, "Edit Snippet");
        form.fields[1].value = "Best,\r\nYou".into();
        let (id, input) = form.check_snippet().unwrap();
        assert_eq!(id, Some(7));
        assert_eq!(input.content, "Best,\nYou");
        assert_eq!((input.category.as_str(), input.favourite, input.enabled), ("Mail", true, false));
    }

    #[test]
    fn a_snippet_problem_points_at_its_field() {
        let mut form = InlineForm::snippet(None);
        assert!(form.fields[1].multiline);
        assert_eq!(form.check_snippet().unwrap_err().0, 0);
        form.fields[0].value = "Sig".into();
        assert_eq!(form.check_snippet().unwrap_err().0, 1);
        form.fields[1].value = "Best".into();
        form.fields[2].value = "a b".into();
        assert_eq!(form.check_snippet().unwrap_err().0, 2);
        form.fields[2].value = String::new();
        assert_eq!(form.check_snippet().unwrap().0, None);
        assert!(form.note().contains("by name"));
    }
}
