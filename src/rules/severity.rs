use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Severity {
    Info,
    Minor,
    Major,
    Critical,
}

impl Severity {
    /// Parse from config string. Case-insensitive.
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "info" => Some(Self::Info),
            "minor" => Some(Self::Minor),
            "major" => Some(Self::Major),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }

    /// Title-case severity string for documentation output.
    pub fn title_case(&self) -> &'static str {
        match self {
            Severity::Info => "Info",
            Severity::Minor => "Minor",
            Severity::Major => "Major",
            Severity::Critical => "Critical",
        }
    }
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(match self {
            Severity::Info => "INFO",
            Severity::Minor => "MINOR",
            Severity::Major => "MAJOR",
            Severity::Critical => "CRITICAL",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Severity;

    #[test]
    fn display_without_a_width_writes_the_bare_upper_case_name_of_every_level() {
        let written = [
            Severity::Info,
            Severity::Minor,
            Severity::Major,
            Severity::Critical,
        ]
        .map(|severity| format!("{severity}"));

        assert_eq!(written, ["INFO", "MINOR", "MAJOR", "CRITICAL"]);
    }

    #[test]
    fn display_with_a_left_aligned_width_pads_the_name_on_the_right() {
        assert_eq!(format!("{:<8}|", Severity::Info), "INFO    |");
        assert_eq!(format!("{:<8}|", Severity::Major), "MAJOR   |");
        assert_eq!(format!("{:<8}|", Severity::Critical), "CRITICAL|");
    }

    #[test]
    fn display_with_a_right_aligned_width_pads_the_name_on_the_left() {
        assert_eq!(format!("{:>10}|", Severity::Minor), "     MINOR|");
        assert_eq!(format!("{:>10}|", Severity::Critical), "  CRITICAL|");
    }

    #[test]
    fn display_with_a_width_narrower_than_the_name_writes_the_whole_name() {
        assert_eq!(format!("{:<3}|", Severity::Critical), "CRITICAL|");
    }
}
