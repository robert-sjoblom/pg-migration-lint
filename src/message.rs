//! The message of a finding: its text, and which parts of that text the
//! linter itself wrote as code (a keyword, an annotation, a config key).
//!
//! A pull request comment shows those parts as Markdown code spans. Text
//! from a migration is chosen by the pull request's author and must never
//! be shown as code the linter vouches for, so the two are told apart where
//! the message is built, and not by searching the finished text:
//!
//! - [`finding_message!`] takes its template as a string literal, with
//!   backticks around the template's own code;
//! - a placeholder inside backticks takes a [`Code`] and nothing else, and
//!   [`code!`] makes a `Code` from a string literal;
//! - every other placeholder is text, whatever its value holds.
//!
//! Only a constant of the build can become code or a template. The two
//! macros take a literal. What they expand to is public, as a macro used in
//! the binary crate can call nothing less, and hidden from the
//! documentation. `Code::of` and `Template::of` take their text from an
//! associated constant of a type (`CodeLiteral`, `TemplateLiteral`), and a
//! constant cannot hold a string made at run time, a leaked one included.
//! Both check the text in a `const`, so text they reject fails the build.
//! Nothing public here panics in a run. The checks a macro makes first, to
//! get the build error at its own line, are functions that return what is
//! wrong, and the panic is in the macro's `const`.
//!
//! A `String` does not turn into a [`Message`], so a rule has no way around
//! the template.

use std::fmt::Display;
use std::ops::Range;

use serde::{Serialize, Serializer};

use crate::neutralise::markdown::Run;

/// Text written in the linter's source that a message shows as code. Made
/// by [`code!`].
///
/// It has no `Display`, so it cannot be formatted into a `String` and lose
/// what it is on the way into a message:
///
/// ```compile_fail
/// use pg_migration_lint::message::code;
///
/// let commit = code!("COMMIT");
/// let _ = format!("Take the {commit} out.");
/// ```
///
/// No run-time string gets in, not through the trait behind [`code!`]
/// either, as a constant cannot hold one:
///
/// ```compile_fail
/// use pg_migration_lint::message::{Code, CodeLiteral};
///
/// let table_from_a_migration: &'static str = String::from("orders").leak();
/// struct FromAMigration;
/// impl CodeLiteral for FromAMigration {
///     const TEXT: &'static str = table_from_a_migration;
/// }
/// let _ = Code::of::<FromAMigration>();
/// ```
///
/// ```compile_fail
/// use pg_migration_lint::message::Code;
///
/// let _ = Code("COMMIT");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Code(&'static str);

impl Code {
    /// The code [`code!`] makes of its literal, the `TEXT` of `L`. The text
    /// is checked in a `const`: a text that is empty or only whitespace
    /// fails the build, wherever this is called from.
    #[doc(hidden)]
    pub const fn of<L: CodeLiteral>() -> Self {
        const {
            if let Some(problem) = Self::problem_with(L::TEXT) {
                panic!("{}", problem)
            }
            Self(L::TEXT)
        }
    }

    /// What [`Code::of`] rejects the text for, if it does: it is empty or
    /// only ASCII whitespace, which CommonMark does not render as the code
    /// span it was written as. [`code!`] asks first, in a constant of its
    /// own, so that the build error points at the literal.
    #[doc(hidden)]
    pub const fn problem_with(written_in_the_linter: &str) -> Option<&'static str> {
        if is_shown(written_in_the_linter.as_bytes()) {
            None
        } else {
            Some("code is empty or only whitespace")
        }
    }
}

/// A type that stands for one string constant, as [`code!`] writes one for
/// its literal. A constant is the only way text reaches [`Code::of`].
#[doc(hidden)]
pub trait CodeLiteral {
    /// The text of the code.
    const TEXT: &'static str;
}

/// A type that stands for one template and the names of its arguments, as
/// [`finding_message!`] writes one for its literal.
#[doc(hidden)]
pub trait TemplateLiteral {
    /// The template.
    const TEMPLATE: &'static str;
    /// The names of the arguments, in the order they are listed.
    const ARGUMENTS: &'static [&'static str];
}

const fn is_shown(code: &[u8]) -> bool {
    let mut index = 0;
    while index < code.len() {
        if !code[index].is_ascii_whitespace() {
            return true;
        }
        index += 1;
    }
    false
}

/// A [`Code`] of a string literal, checked when the linter is built: the
/// literal may not be empty or only whitespace.
///
/// ```
/// use pg_migration_lint::message::{Code, code};
///
/// const NO_TRANSACTION: Code = code!("-- +goose NO TRANSACTION");
/// ```
///
/// Only a literal is taken, so text from a migration cannot become code:
///
/// ```compile_fail
/// use pg_migration_lint::message::code;
///
/// let table_from_a_migration: &'static str = String::from("orders").leak();
/// let _ = code!(table_from_a_migration);
/// ```
///
/// ```compile_fail
/// use pg_migration_lint::message::code;
///
/// let _ = code!(" \t");
/// ```
#[doc(hidden)]
#[macro_export]
macro_rules! __code {
    ($written_in_the_linter:literal) => {{
        struct Written;
        impl $crate::message::CodeLiteral for Written {
            const TEXT: &'static str = $written_in_the_linter;
        }
        const CODE: $crate::message::Code = {
            if let Some(problem) =
                $crate::message::Code::problem_with(<Written as $crate::message::CodeLiteral>::TEXT)
            {
                ::core::panic!("{}", problem)
            }
            $crate::message::Code::of::<Written>()
        };
        CODE
    }};
}
#[doc(inline)]
pub use __code as code;

/// A finding's message.
///
/// It compares with strings and serialises as a plain string. It has no
/// `Display` and does not deref to `str`: formatting it into another string
/// would drop its code without a trace. Put it in a [`finding_message!`]
/// placeholder to keep the code, or call [`as_str`](Self::as_str) where
/// only the text is wanted.
///
/// [`finding_message!`] is the only way to make one with text. A `String`
/// does not convert, so a rule cannot pass `format!(..)` and skip the
/// template:
///
/// ```compile_fail
/// use pg_migration_lint::message::Message;
///
/// let _: Message = format!("DROP TABLE '{}'", "orders").into();
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    text: String,
    /// Byte ranges of `text`, in order, none empty and no two touching.
    code: Vec<Range<usize>>,
}

impl Message {
    /// The whole message as plain text.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The message in pieces, text and code taking turns, none empty.
    pub fn runs(&self) -> impl Iterator<Item = Run<'_>> {
        let mut text_start = 0;
        self.code
            .iter()
            .flat_map(move |code| {
                let text_before = Run::Text(&self.text[text_start..code.start]);
                text_start = code.end;
                [text_before, Run::Code(&self.text[code.clone()])]
            })
            .chain(std::iter::once_with(move || {
                Run::Text(&self.text[self.code.last().map_or(0, |code| code.end)..])
            }))
            .filter(|run| !matches!(run, Run::Text("")))
    }

    fn push_text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn push_code(&mut self, code: &str) {
        if code.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(code);
        let end = self.text.len();
        match self.code.last_mut() {
            Some(last) if last.end == start => last.end = end,
            _ => self.code.push(start..end),
        }
    }

    fn push_message(&mut self, message: &Message) {
        for run in message.runs() {
            match run {
                Run::Text(text) => self.push_text(text),
                Run::Code(code) => self.push_code(code),
            }
        }
    }
}

impl Serialize for Message {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text)
    }
}

/// A message of text alone, for a test that needs a finding and does not
/// care how its message was made. Rules use [`finding_message!`].
#[cfg(test)]
pub(crate) fn plain_message_for_tests(text: impl Into<String>) -> Message {
    Message {
        text: text.into(),
        code: Vec::new(),
    }
}

impl PartialEq<str> for Message {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Message {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<String> for Message {
    fn eq(&self, other: &String) -> bool {
        self.text == *other
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateError {
    PlaceholderNotClosed,
    PlaceholderIsNotAName,
    LoneClosingBrace,
    BacktickNotClosed,
    BlankCode,
    PlaceholderWithoutArgument,
    ArgumentWithoutPlaceholder,
    ArgumentInsideAndOutsideBackticks,
    ArgumentListedTwice,
}

impl TemplateError {
    /// A panic in a `const` cannot format, so each text is fixed and names
    /// neither the placeholder nor the argument.
    const fn description(self) -> &'static str {
        match self {
            Self::PlaceholderNotClosed => "a placeholder in the template is not closed",
            Self::PlaceholderIsNotAName => {
                "a placeholder in the template is not a name: \
                 write no positional placeholder and no format spec"
            }
            Self::LoneClosingBrace => "a closing brace in the template is not doubled",
            Self::BacktickNotClosed => "a backtick in the template is not closed",
            Self::BlankCode => "code in the template is only whitespace",
            Self::PlaceholderWithoutArgument => "a placeholder in the template has no argument",
            Self::ArgumentWithoutPlaceholder => "an argument has no placeholder in the template",
            Self::ArgumentInsideAndOutsideBackticks => {
                "an argument has placeholders both inside and outside backticks"
            }
            Self::ArgumentListedTwice => "an argument is listed twice",
        }
    }
}

#[derive(Clone, Copy)]
enum Part {
    Literal { start: usize, end: usize },
    Backtick,
    EscapedBacktick,
    Placeholder { start: usize, end: usize },
    OpenBrace,
    CloseBrace,
    End,
}

/// A part only ever starts or ends at an ASCII byte, so the ranges it holds
/// are on character boundaries of the template.
const fn part_at(template: &[u8], position: usize) -> Result<(Part, usize), TemplateError> {
    if position >= template.len() {
        return Ok((Part::End, position));
    }
    let is_doubled = position + 1 < template.len() && template[position + 1] == template[position];
    match template[position] {
        b'`' if is_doubled => Ok((Part::EscapedBacktick, position + 2)),
        b'`' => Ok((Part::Backtick, position + 1)),
        b'{' if is_doubled => Ok((Part::OpenBrace, position + 2)),
        b'}' if is_doubled => Ok((Part::CloseBrace, position + 2)),
        b'}' => Err(TemplateError::LoneClosingBrace),
        b'{' => {
            let start = position + 1;
            let mut end = start;
            while end < template.len() && template[end] != b'}' {
                if !(template[end].is_ascii_alphanumeric() || template[end] == b'_') {
                    return Err(TemplateError::PlaceholderIsNotAName);
                }
                end += 1;
            }
            if end >= template.len() {
                return Err(TemplateError::PlaceholderNotClosed);
            }
            if end == start {
                return Err(TemplateError::PlaceholderIsNotAName);
            }
            Ok((Part::Placeholder { start, end }, end + 1))
        }
        _ => {
            let mut end = position;
            while end < template.len() && !matches!(template[end], b'`' | b'{' | b'}') {
                end += 1;
            }
            Ok((
                Part::Literal {
                    start: position,
                    end,
                },
                end,
            ))
        }
    }
}

const fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

const fn is_placeholder_of(template: &[u8], start: usize, end: usize, argument: &[u8]) -> bool {
    let (up_to_end, _) = template.split_at(end);
    let (_, name) = up_to_end.split_at(start);
    same_bytes(name, argument)
}

struct PlaceholdersOf {
    inside_backticks: bool,
    outside_backticks: bool,
}

const fn placeholders_of(template: &str, argument: &str) -> Result<PlaceholdersOf, TemplateError> {
    let template = template.as_bytes();
    let mut found = PlaceholdersOf {
        inside_backticks: false,
        outside_backticks: false,
    };
    let mut position = 0;
    let mut in_code = false;
    let mut code_is_shown = false;
    loop {
        let (part, next) = match part_at(template, position) {
            Ok(part_and_next) => part_and_next,
            Err(error) => return Err(error),
        };
        match part {
            Part::End => break,
            Part::Backtick => {
                if in_code && !code_is_shown {
                    return Err(TemplateError::BlankCode);
                }
                in_code = !in_code;
                code_is_shown = false;
            }
            Part::Literal { start, end } => {
                let (up_to_end, _) = template.split_at(end);
                let (_, literal) = up_to_end.split_at(start);
                if is_shown(literal) {
                    code_is_shown = true;
                }
            }
            Part::Placeholder { start, end } => {
                code_is_shown = true;
                if is_placeholder_of(template, start, end, argument.as_bytes()) {
                    if in_code {
                        found.inside_backticks = true;
                    } else {
                        found.outside_backticks = true;
                    }
                }
            }
            Part::EscapedBacktick | Part::OpenBrace | Part::CloseBrace => code_is_shown = true,
        }
        position = next;
    }
    if in_code {
        return Err(TemplateError::BacktickNotClosed);
    }
    Ok(found)
}

const fn is_listed(arguments: &[&str], name: &[u8], from: usize) -> bool {
    let mut index = from;
    while index < arguments.len() {
        if same_bytes(arguments[index].as_bytes(), name) {
            return true;
        }
        index += 1;
    }
    false
}

const fn check(template: &str, arguments: &[&str]) -> Result<(), TemplateError> {
    if let Err(error) = placeholders_of(template, "") {
        return Err(error);
    }
    let mut index = 0;
    while index < arguments.len() {
        match placeholders_of(template, arguments[index]) {
            Err(error) => return Err(error),
            Ok(PlaceholdersOf {
                inside_backticks: false,
                outside_backticks: false,
            }) => return Err(TemplateError::ArgumentWithoutPlaceholder),
            Ok(PlaceholdersOf {
                inside_backticks: true,
                outside_backticks: true,
            }) => return Err(TemplateError::ArgumentInsideAndOutsideBackticks),
            Ok(_) => {}
        }
        if is_listed(arguments, arguments[index].as_bytes(), index + 1) {
            return Err(TemplateError::ArgumentListedTwice);
        }
        index += 1;
    }
    let bytes = template.as_bytes();
    let mut position = 0;
    loop {
        let (part, next) = match part_at(bytes, position) {
            Ok(part_and_next) => part_and_next,
            Err(error) => return Err(error),
        };
        match part {
            Part::End => return Ok(()),
            Part::Placeholder { start, end } => {
                let (up_to_end, _) = bytes.split_at(end);
                let (_, name) = up_to_end.split_at(start);
                if !is_listed(arguments, name, 0) {
                    return Err(TemplateError::PlaceholderWithoutArgument);
                }
            }
            _ => {}
        }
        position = next;
    }
}

/// A template that [`finding_message!`] has checked against its argument
/// names. Public, like everything of it, because a macro used outside this
/// crate can name nothing less.
///
/// Only [`Template::of`] makes one outside this module:
///
/// ```compile_fail
/// use pg_migration_lint::message::Template;
///
/// let _ = Template("`DROP TABLE`");
/// ```
///
/// and no run-time string gets in through it:
///
/// ```compile_fail
/// use pg_migration_lint::message::{Template, TemplateLiteral};
///
/// let from_a_migration: &'static str = String::from("`DROP TABLE`").leak();
/// struct FromAMigration;
/// impl TemplateLiteral for FromAMigration {
///     const TEMPLATE: &'static str = from_a_migration;
///     const ARGUMENTS: &'static [&'static str] = &[];
/// }
/// let _ = Template::of::<FromAMigration>();
/// ```
#[doc(hidden)]
pub struct Template(&'static str);

impl Template {
    /// The template of `L`, checked against the argument names of `L` in a
    /// `const`: one that is not well formed, or whose placeholders and
    /// arguments are not the same names, fails the build, wherever this is
    /// called from.
    pub const fn of<L: TemplateLiteral>() -> Self {
        const {
            if let Some(problem) = Self::problem_with(L::TEMPLATE, L::ARGUMENTS) {
                panic!("{}", problem)
            }
            Self(L::TEMPLATE)
        }
    }

    /// What [`Template::of`] rejects the template for, if it does: it is
    /// not well formed, or its placeholders and `arguments` are not the same
    /// names. [`finding_message!`] asks first, in a constant of its own, so
    /// that the build error points at the template.
    pub const fn problem_with(template: &str, arguments: &[&str]) -> Option<&'static str> {
        match check(template, arguments) {
            Ok(()) => None,
            Err(error) => Some(error.description()),
        }
    }

    /// Whether the placeholder of `argument` stands inside backticks.
    pub const fn places_in_code(&self, argument: &str) -> bool {
        matches!(
            placeholders_of(self.0, argument),
            Ok(PlaceholdersOf {
                inside_backticks: true,
                ..
            })
        )
    }

    /// The message this template gives with `arguments` in its
    /// placeholders. Only the template's own backticks make code: a
    /// backtick in an argument is text like any other character.
    pub fn filled(&self, arguments: &[(&'static str, Argument)]) -> Message {
        let template = self.0;
        let mut message = Message::default();
        let mut position = 0;
        let mut in_code = false;
        let push = |message: &mut Message, in_code: bool, written_in_the_template: &str| {
            if in_code {
                message.push_code(written_in_the_template);
            } else {
                message.push_text(written_in_the_template);
            }
        };
        while let Ok((part, next)) = part_at(template.as_bytes(), position) {
            match part {
                Part::End => break,
                Part::Backtick => in_code = !in_code,
                Part::EscapedBacktick => push(&mut message, in_code, "`"),
                Part::OpenBrace => push(&mut message, in_code, "{"),
                Part::CloseBrace => push(&mut message, in_code, "}"),
                Part::Literal { start, end } => push(&mut message, in_code, &template[start..end]),
                Part::Placeholder { start, end } => {
                    let argument = arguments
                        .iter()
                        .find(|(name, _)| *name == &template[start..end])
                        .map(|(_, argument)| argument);
                    match argument {
                        Some(Argument::Text(text)) => message.push_text(text),
                        Some(Argument::Code(code)) => message.push_code(code.0),
                        Some(Argument::Message(inner)) => message.push_message(inner),
                        None => message.push_text(&template[start - 1..end + 1]),
                    }
                }
            }
            position = next;
        }
        message
    }
}

/// What fills one placeholder of a [`Template`].
#[doc(hidden)]
pub enum Argument {
    /// Text, wherever its placeholder stands.
    Text(String),
    /// Code written in the linter.
    Code(Code),
    /// Another message, which keeps its own code.
    Message(Message),
}

/// A value for a placeholder outside backticks: anything with a `Display`,
/// which becomes text, or a [`Message`], which keeps its code. A [`Code`] is
/// neither, so it cannot end up as text by mistake.
#[doc(hidden)]
pub trait IntoTextArgument {
    /// The value as the argument of a placeholder outside backticks.
    fn into_text_argument(self) -> Argument;
}

impl<T: Display> IntoTextArgument for T {
    fn into_text_argument(self) -> Argument {
        Argument::Text(self.to_string())
    }
}

impl IntoTextArgument for Message {
    fn into_text_argument(self) -> Argument {
        Argument::Message(self)
    }
}

/// A placeholder of a template, inside backticks (`Slot<true>`) or outside
/// them (`Slot<false>`). [`finding_message!`] picks the one the template
/// says, and with it the type the placeholder's value must have.
#[doc(hidden)]
pub struct Slot<const IN_CODE: bool>;

impl Slot<true> {
    /// The argument of a placeholder inside backticks.
    pub fn filled_with(code: Code) -> Argument {
        Argument::Code(code)
    }
}

impl Slot<false> {
    /// The argument of a placeholder outside backticks.
    pub fn filled_with(value: impl IntoTextArgument) -> Argument {
        value.into_text_argument()
    }
}

/// Builds a [`Message`] from a template literal and its named arguments,
/// `name = value` or `name` alone for a variable of that name:
///
/// ```
/// use pg_migration_lint::message::{code, finding_message};
///
/// let table = "orders";
/// let message = finding_message!(
///     "`DROP TABLE` '{table}' `{option}` removes an existing table. See {{docs}}.",
///     table,
///     option = code!("CASCADE")
/// );
/// assert_eq!(message, "DROP TABLE 'orders' CASCADE removes an existing table. See {docs}.");
/// ```
///
/// The template's syntax is `format!`'s with one more character. `{name}`
/// is a placeholder, always named and without a format spec. `{{` and `}}`
/// are braces. A backtick starts or ends code of the linter, and two
/// backticks in a row are one backtick of the message.
///
/// The template is checked when the linter is built: every placeholder has
/// an argument, every argument a placeholder, and no code is only
/// whitespace.
/// A placeholder inside backticks takes a [`Code`] and nothing else, so a
/// name from a migration does not compile there:
///
/// ```compile_fail
/// use pg_migration_lint::message::finding_message;
///
/// let table_from_a_migration = String::from("orders");
/// let _ = finding_message!("`DROP TABLE {table}`", table = table_from_a_migration);
/// ```
///
/// A placeholder outside backticks does not take a [`Code`]:
///
/// ```compile_fail
/// use pg_migration_lint::message::{code, finding_message};
///
/// let _ = finding_message!("Take the {keyword} out.", keyword = code!("COMMIT"));
/// ```
///
/// The template is a literal:
///
/// ```compile_fail
/// use pg_migration_lint::message::finding_message;
///
/// let from_a_migration: &'static str = String::from("`DROP TABLE`").leak();
/// let _ = finding_message!(from_a_migration);
/// ```
// Each use of the template is a block of its own that holds no expression
// of the caller, so no argument can name what the block declares. The
// `const` item in it is what makes `cargo check` evaluate the check.
#[doc(hidden)]
#[macro_export]
macro_rules! __finding_message {
    ($template:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::__finding_message!(@filled $template [$($name)*] $(($name $(= $value)?))*)
    };
    (@filled $template:literal $names:tt $(($name:ident $(= $value:expr)?))*) => {
        $crate::__finding_message!(@checked $template $names).filled(&[$((
            stringify!($name),
            $crate::message::Slot::<{
                $crate::__finding_message!(@checked $template $names)
                    .places_in_code(stringify!($name))
            }>::filled_with($crate::__finding_message!(@value $name $(= $value)?)),
        )),*])
    };
    (@checked $template:literal [$($name:ident)*]) => {
        {
            struct Written;
            impl $crate::message::TemplateLiteral for Written {
                const TEMPLATE: &'static str = $template;
                const ARGUMENTS: &'static [&'static str] = &[$(stringify!($name)),*];
            }
            const CHECKED: $crate::message::Template = {
                if let Some(problem) = $crate::message::Template::problem_with(
                    <Written as $crate::message::TemplateLiteral>::TEMPLATE,
                    <Written as $crate::message::TemplateLiteral>::ARGUMENTS,
                ) {
                    ::core::panic!("{}", problem)
                }
                $crate::message::Template::of::<Written>()
            };
            CHECKED
        }
    };
    (@value $name:ident) => {
        $name
    };
    (@value $name:ident = $value:expr) => {
        $value
    };
}
#[doc(inline)]
pub use __finding_message as finding_message;

#[cfg(test)]
mod tests;
