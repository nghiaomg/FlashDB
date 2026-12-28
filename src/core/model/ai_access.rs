//! How far the chat's AI may act without the user pressing Run.

/// The chat's permission for the AI's scripts. A connection that is read-only
/// refuses writes whatever is chosen here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiAccess {
    /// Every script waits for the user to run it.
    #[default]
    Ask,
    /// Scripts that only read run on their own, in a session that cannot write.
    Reads,
    /// Every script runs on its own, writes included.
    Full,
}

impl AiAccess {
    /// The choices, in the order the menus list them.
    pub const ALL: [AiAccess; 3] = [AiAccess::Ask, AiAccess::Reads, AiAccess::Full];

    /// The name it is stored under.
    pub fn key(self) -> &'static str {
        match self {
            AiAccess::Ask => "ask",
            AiAccess::Reads => "reads",
            AiAccess::Full => "full",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|access| access.key() == key)
    }

    /// The translation key of its name in the menus.
    pub fn label_key(self) -> &'static str {
        match self {
            AiAccess::Ask => "chat.accessAsk",
            AiAccess::Reads => "chat.accessReads",
            AiAccess::Full => "chat.accessFull",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_is_stored_under_its_own_key() {
        for access in AiAccess::ALL {
            assert_eq!(AiAccess::from_key(access.key()), Some(access));
        }
        assert_eq!(AiAccess::from_key("nope"), None);
        assert_eq!(AiAccess::default(), AiAccess::Ask);
    }
}
