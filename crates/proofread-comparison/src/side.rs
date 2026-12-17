#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Original,
    Modified,
}

impl Side {
    pub fn token(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Modified => "modified",
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "original" => Some(Self::Original),
            "modified" => Some(Self::Modified),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Side;

    #[test]
    fn the_tokens_saved_data_holds_never_change() {
        assert_eq!(Side::Original.token(), "original");
        assert_eq!(Side::Modified.token(), "modified");
        assert_eq!(Side::from_token("original"), Some(Side::Original));
        assert_eq!(Side::from_token("modified"), Some(Side::Modified));
        assert_eq!(Side::from_token("Original"), None);
        assert_eq!(Side::from_token(""), None);
    }
}
