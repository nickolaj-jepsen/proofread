use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

// Copied from the Kit's catalog (`assets/icons`, ISC licensed, see `LICENSE-LUCIDE` there).
const EXTRA_ICONS: &[(&str, &[u8])] = &[
    (
        "icons/cloud.svg",
        include_bytes!("../assets/icons/cloud.svg"),
    ),
    (
        "icons/file-diff.svg",
        include_bytes!("../assets/icons/file-diff.svg"),
    ),
    (
        "icons/git-branch.svg",
        include_bytes!("../assets/icons/git-branch.svg"),
    ),
    (
        "icons/message-circle.svg",
        include_bytes!("../assets/icons/message-circle.svg"),
    ),
    (
        "icons/message-square.svg",
        include_bytes!("../assets/icons/message-square.svg"),
    ),
    ("icons/tag.svg", include_bytes!("../assets/icons/tag.svg")),
    (
        "icons/thumbs-up.svg",
        include_bytes!("../assets/icons/thumbs-up.svg"),
    ),
];

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match EXTRA_ICONS.iter().find(|(extra, _)| *extra == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(
            EXTRA_ICONS
                .iter()
                .filter(|(extra, _)| extra.starts_with(path))
                .map(|(extra, _)| SharedString::from(*extra)),
        );
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn the_icons_the_app_adds_all_load() {
        for icon in [
            IconName::GitBranch,
            IconName::Tag,
            IconName::Cloud,
            IconName::MessageSquare,
            IconName::MessageCircle,
            IconName::FileDiff,
            IconName::ThumbsUp,
        ] {
            let path = icon.path();
            let bytes = Assets.load(&path).ok().flatten();
            assert!(
                bytes.is_some_and(|bytes| bytes.starts_with(b"<svg")),
                "{path} loads"
            );
        }
        assert!(
            Assets.load("icons/check.svg").ok().flatten().is_some(),
            "the Kit's own icons still load"
        );
    }
}
