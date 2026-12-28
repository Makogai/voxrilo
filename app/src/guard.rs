//! Decides whether typing into the focused field is safe.

use voxrilo_core::session::InsertOutcome;

/// What is known about the field, at the moment of typing.
#[derive(Debug, Clone, Copy)]
pub struct Situation<'a> {
    /// Same window and control as when dictation began. Always true when the
    /// user explicitly asked to insert into the current field.
    pub same_window: bool,
    pub elevated: bool,
    /// Element id at the start; `None` if unknown or irrelevant.
    pub started_in: Option<&'a [i32]>,
    /// Element id and whether it is a password field; `None` if the app did
    /// not answer.
    pub now: Option<(&'a [i32], bool)>,
    pub allow_unverified: bool,
}

/// `Inserted` means that typing may go ahead.
pub fn verdict(s: Situation<'_>) -> InsertOutcome {
    if !s.same_window {
        return InsertOutcome::TargetChanged;
    }
    if s.elevated {
        return InsertOutcome::Elevated;
    }
    let Some((id, is_password)) = s.now else {
        return if s.allow_unverified {
            InsertOutcome::Inserted
        } else {
            InsertOutcome::Unverified
        };
    };
    if is_password {
        return InsertOutcome::SecureField;
    }
    match s.started_in {
        // An empty id means that the app does not identify its elements.
        Some(before) if !before.is_empty() && !id.is_empty() && before != id => {
            InsertOutcome::TargetChanged
        }
        _ => InsertOutcome::Inserted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: Situation<'_> = Situation {
        same_window: true,
        elevated: false,
        started_in: Some(&[42, 1]),
        now: Some((&[42, 1], false)),
        allow_unverified: false,
    };

    #[test]
    fn unchanged_field_may_be_typed_into() {
        assert_eq!(verdict(OK), InsertOutcome::Inserted);
    }

    #[test]
    fn another_window_or_field_is_never_typed_into() {
        assert_eq!(
            verdict(Situation {
                same_window: false,
                ..OK
            }),
            InsertOutcome::TargetChanged
        );
        let moved = Situation {
            now: Some((&[42, 2], false)),
            ..OK
        };
        assert_eq!(verdict(moved), InsertOutcome::TargetChanged);
    }

    #[test]
    fn password_fields_are_refused_even_when_unverified_typing_is_allowed() {
        let s = Situation {
            now: Some((&[42, 1], true)),
            allow_unverified: true,
            ..OK
        };
        assert_eq!(verdict(s), InsertOutcome::SecureField);
    }

    #[test]
    fn unanswered_check_follows_the_setting() {
        let s = Situation { now: None, ..OK };
        assert_eq!(verdict(s), InsertOutcome::Unverified);
        assert_eq!(
            verdict(Situation {
                allow_unverified: true,
                ..s
            }),
            InsertOutcome::Inserted
        );
    }

    #[test]
    fn apps_without_element_ids_rely_on_the_window() {
        assert_eq!(
            verdict(Situation {
                started_in: Some(&[]),
                ..OK
            }),
            InsertOutcome::Inserted
        );
        assert_eq!(
            verdict(Situation {
                started_in: None,
                ..OK
            }),
            InsertOutcome::Inserted
        );
    }

    #[test]
    fn elevated_apps_are_reported_as_such() {
        assert_eq!(
            verdict(Situation {
                elevated: true,
                ..OK
            }),
            InsertOutcome::Elevated
        );
    }
}
