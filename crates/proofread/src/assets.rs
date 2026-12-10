//! The application's assets: the Kit's default icon bundle, and the few Lucide
//! icons Proofread draws beyond it.
//!
//! The Kit embeds only its default icons unless an application takes the whole
//! Lucide catalog, which is several megabytes for the handful used here. These
//! are copied from the Kit's catalog (`assets/icons`, ISC licensed, see
//! `LICENSE-LUCIDE` there) and served at the path the Kit's `IconName` gives.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// The icons beyond the Kit's default bundle, by the path an `IconName` loads.
const EXTRA_ICONS: &[(&str, &[u8])] = &[
    (
        "icons/cloud.svg",
        include_bytes!("../assets/icons/cloud.svg"),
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
];

/// The Kit's default assets, with Proofread's extra icons.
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

    /// Every icon a commit row or a file row draws loads, whether the Kit
    /// bundles it or not.
    #[test]
    fn the_icons_the_rows_draw_all_load() {
        for icon in [
            IconName::GitBranch,
            IconName::Tag,
            IconName::Cloud,
            IconName::MessageSquare,
            IconName::MessageCircle,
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
