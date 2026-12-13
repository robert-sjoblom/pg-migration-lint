//! Which run a comment belongs to.
//!
//! Several `github-review` runs can lint one pull request, such as one job
//! per service of a monorepo. Every comment a run writes carries the run's
//! [`CommentScope`] in its hidden marker, and a run reconciles only the
//! comments of its own scope, so the runs leave each other's comments
//! alone.
//!
//! A comment without a scope was written before scopes existed. Any run
//! takes it for its own; the first run to edit it gives it its scope.

use std::path::Path;

use super::super::filter::PathNormalizer;
use super::super::{github_path, single_line};

const SCOPE_ATTRIBUTE: &str = " scope=";

/// The scope of a run at the repository root that names no config file.
const ROOT_SCOPE: &str = ".";

/// The longest scope token a marker holds, in bytes. A summary comment
/// names its scope twice, and GitHub rejects a body over 65536 characters.
pub(super) const MAX_TOKEN_BYTES: usize = 200;

/// The scope [`CommentScope::of_run`] gives a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunScope {
    /// The scope of the run's comments.
    pub scope: CommentScope,
    /// What to tell the user on stderr about a derived scope that later
    /// runs may not get again.
    pub warning: Option<String>,
}

/// The 64-bit FNV-1a hash of `bytes`. Implemented here because a marker
/// written by one release has to be read by every later one, and `std`'s
/// hasher makes no such promise.
pub(super) fn fnv1a_64(bytes: impl Iterator<Item = u8>) -> u64 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

    bytes.fold(FNV_OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

/// What a run lints, as far as its pull request comments are concerned:
/// two runs with the same scope own the same comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentScope {
    name: String,
    token: String,
}

impl CommentScope {
    /// The scope called `name`, or `None` when `name` is blank. Line breaks
    /// and runs of whitespace in `name` count as one space.
    pub fn named(name: &str) -> Option<Self> {
        let name = single_line(name);
        (!name.is_empty()).then(|| Self {
            token: marker_token(&name),
            name,
        })
    }

    /// The scope of a run at the repository root that names no config file.
    pub fn root() -> Self {
        Self {
            name: ROOT_SCOPE.to_string(),
            token: ROOT_SCOPE.to_string(),
        }
    }

    /// The scope of this run: `explicit` (`--comment-scope`) unless it is
    /// absent or blank, and otherwise where the run lints, relative to the
    /// repository root so that it is the same on every push and every
    /// runner. That is the path of the `config` file when `--config` names
    /// one other than `pg-migration-lint.toml` in the working directory,
    /// and the working directory itself otherwise: `.` at the root.
    ///
    /// The config file is named by its path as written
    /// ([`PathNormalizer::repo_relative_as_written`]), never by what a
    /// symlink there points to: two services that each link `lint.toml` to
    /// one shared file are two targets.
    ///
    /// A config file or working directory outside the repository is named
    /// by its absolute path, which runners with different checkout
    /// directories do not share; the result then has a warning. A derived
    /// scope whose token is longer than [`MAX_TOKEN_BYTES`] keeps the
    /// start of the token and ends in a hash of all of it.
    ///
    /// # Errors
    ///
    /// Returns an error when the token of `explicit` is longer than
    /// [`MAX_TOKEN_BYTES`].
    pub fn of_run(
        explicit: Option<&str>,
        config: Option<&Path>,
        paths: &PathNormalizer,
    ) -> anyhow::Result<RunScope> {
        if let Some(scope) = explicit.and_then(Self::named) {
            anyhow::ensure!(
                scope.token.len() <= MAX_TOKEN_BYTES,
                "--comment-scope is too long: it takes {} bytes in a comment's marker and the \
                 limit is {MAX_TOKEN_BYTES}. A letter, a digit and each of `.`, `_`, `/` and `-` \
                 takes one byte, any other byte of the scope takes three",
                scope.token.len(),
            );
            return Ok(RunScope {
                scope,
                warning: None,
            });
        }

        let default_config = paths.repo_relative_as_written(Path::new(crate::DEFAULT_CONFIG_FILE));
        let path = config
            .map(|config| paths.repo_relative_as_written(config))
            .filter(|config| *config != default_config)
            .unwrap_or_else(|| paths.repo_relative_as_written(Path::new(".")));

        let scope = Self::named(&github_path(&path))
            .unwrap_or_else(Self::root)
            .with_token_within_the_limit();
        let warning = path.is_absolute().then(|| {
            format!(
                "Warning: the comment scope '{}' is an absolute path, because this run lints \
                 from outside the repository root. A runner with another checkout or temporary \
                 directory gets another scope and does not find this run's comments. Set \
                 --comment-scope (the action's comment-scope input) to a name of your own.",
                scope.name
            )
        });
        Ok(RunScope { scope, warning })
    }

    /// This scope with a token of at most [`MAX_TOKEN_BYTES`]: its own, or
    /// the start of its own, `.` and the 64-bit FNV-1a hash of all of it as
    /// 16 hex digits.
    fn with_token_within_the_limit(self) -> Self {
        if self.token.len() <= MAX_TOKEN_BYTES {
            return self;
        }
        const HASH_SUFFIX_BYTES: usize = 17;
        let hash = fnv1a_64(self.token.bytes());
        let kept = &self.token[..MAX_TOKEN_BYTES - HASH_SUFFIX_BYTES];
        Self {
            token: format!("{kept}.{hash:016x}"),
            name: self.name,
        }
    }

    /// The scope as the user or the run's location spelled it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The scope as a marker spells it ([`marker_token`]).
    pub(super) fn token(&self) -> &str {
        &self.token
    }

    /// The scope attribute of this scope's markers.
    pub(super) fn marker_attribute(&self) -> String {
        format!("{SCOPE_ATTRIBUTE}{}", self.token)
    }

    /// Whether a comment whose marker names `scope` is one this run
    /// reconciles: one of its own scope, or one without a scope.
    pub(super) fn owns(&self, scope: Option<&str>) -> bool {
        scope.is_none_or(|token| token == self.token)
    }

    /// What the summary comment's title says after the tool's name: nothing
    /// for [`Self::root`], and the scope's name as a code span otherwise.
    pub(super) fn title_suffix(&self) -> String {
        if self.name == ROOT_SCOPE {
            String::new()
        } else {
            format!(" (`{}`)", self.name.replace('`', "'"))
        }
    }
}

/// `name` in the characters a marker can hold: ASCII letters and digits,
/// `.`, `_`, `/` and `-` stand for themselves, and every other byte of its
/// UTF-8 form is written `%XX`. So is a `-` that follows another one: an
/// HTML comment ends at `-->` and should not hold `--`. Different names
/// have different tokens.
fn marker_token(name: &str) -> String {
    use std::fmt::Write as _;

    let mut token = String::with_capacity(name.len());
    for byte in name.bytes() {
        let stands_for_itself = byte.is_ascii_alphanumeric()
            || matches!(byte, b'.' | b'_' | b'/')
            || (byte == b'-' && !token.ends_with('-'));
        if stands_for_itself {
            token.push(char::from(byte));
        } else {
            let _ = write!(token, "%{byte:02X}");
        }
    }
    token
}

fn is_marker_token(text: &str) -> bool {
    !text.is_empty()
        && !text.contains("--")
        && text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'/' | b'-' | b'%')
        })
}

/// Splits a marker's `attributes` into the token of its leading scope
/// attribute, if it has one, and the attributes after it. `None` when the
/// scope attribute holds anything but a token [`marker_token`] writes.
pub(super) fn split_scope_attribute(attributes: &str) -> Option<(Option<&str>, &str)> {
    let Some(after_name) = attributes.strip_prefix(SCOPE_ATTRIBUTE) else {
        return Some((None, attributes));
    };
    let token_end = after_name.find(' ').unwrap_or(after_name.len());
    let (token, rest) = after_name.split_at(token_end);
    is_marker_token(token).then_some((Some(token), rest))
}
