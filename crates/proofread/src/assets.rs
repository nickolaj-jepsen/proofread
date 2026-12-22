use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

// Copied from the Kit's catalog (`assets/icons`, ISC licensed, see `LICENSE-LUCIDE` there).
const EXTRA_ICONS: &[(&str, &[u8])] = &[
    (
        "icons/cloud.svg",
        include_bytes!("../assets/icons/cloud.svg"),
    ),
    (
        "icons/face-slightly-smiling-plus.svg",
        include_bytes!("../assets/icons/face-slightly-smiling-plus.svg"),
    ),
    (
        "icons/file-diff.svg",
        include_bytes!("../assets/icons/file-diff.svg"),
    ),
    (
        "icons/funnel.svg",
        include_bytes!("../assets/icons/funnel.svg"),
    ),
    (
        "icons/git-branch.svg",
        include_bytes!("../assets/icons/git-branch.svg"),
    ),
    (
        "icons/keyboard.svg",
        include_bytes!("../assets/icons/keyboard.svg"),
    ),
    (
        "icons/layers.svg",
        include_bytes!("../assets/icons/layers.svg"),
    ),
    (
        "icons/list-checks.svg",
        include_bytes!("../assets/icons/list-checks.svg"),
    ),
    (
        "icons/message-circle.svg",
        include_bytes!("../assets/icons/message-circle.svg"),
    ),
    (
        "icons/message-square.svg",
        include_bytes!("../assets/icons/message-square.svg"),
    ),
    (
        "icons/refresh-cw.svg",
        include_bytes!("../assets/icons/refresh-cw.svg"),
    ),
    (
        "icons/rotate-ccw-clock.svg",
        include_bytes!("../assets/icons/rotate-ccw-clock.svg"),
    ),
    ("icons/send.svg", include_bytes!("../assets/icons/send.svg")),
    ("icons/tag.svg", include_bytes!("../assets/icons/tag.svg")),
    (
        "icons/thumbs-up.svg",
        include_bytes!("../assets/icons/thumbs-up.svg"),
    ),
];

// From Noto Emoji v2020-09-16 (Apache 2.0, see `LICENSE-NOTO-EMOJI` there).
const EMOJI: &[(&str, &[u8])] = &[
    (
        "emoji/u1f44d.svg",
        include_bytes!("../assets/emoji/u1f44d.svg"),
    ),
    (
        "emoji/u1f44e.svg",
        include_bytes!("../assets/emoji/u1f44e.svg"),
    ),
    (
        "emoji/u1f604.svg",
        include_bytes!("../assets/emoji/u1f604.svg"),
    ),
    (
        "emoji/u1f389.svg",
        include_bytes!("../assets/emoji/u1f389.svg"),
    ),
    (
        "emoji/u1f615.svg",
        include_bytes!("../assets/emoji/u1f615.svg"),
    ),
    (
        "emoji/u2764.svg",
        include_bytes!("../assets/emoji/u2764.svg"),
    ),
    (
        "emoji/u1f680.svg",
        include_bytes!("../assets/emoji/u1f680.svg"),
    ),
    (
        "emoji/u1f440.svg",
        include_bytes!("../assets/emoji/u1f440.svg"),
    ),
];

fn extra() -> impl Iterator<Item = &'static (&'static str, &'static [u8])> {
    EXTRA_ICONS.iter().chain(EMOJI)
}

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match extra().find(|(extra, _)| *extra == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(
            extra()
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
            IconName::FaceSlightlySmilingPlus,
            IconName::Keyboard,
            IconName::Layers,
            IconName::ListChecks,
            IconName::RefreshCw,
            IconName::RotateCcwClock,
            IconName::Send,
        ] {
            let path = icon.path();
            let bytes = Assets.load(&path).ok().flatten();
            assert!(
                bytes.is_some_and(|bytes| bytes.starts_with(b"<svg")),
                "{path} loads"
            );
        }
        for sign in proofread_ui_discussion::thread_card::PICTURED_SIGNS {
            let path = proofread_ui_discussion::thread_card::picture_of(&format!("{sign}\u{FE0F}"))
                .expect("a pictured sign has a picture");
            assert!(Assets.load(&path).ok().flatten().is_some(), "{path} loads");
        }
        assert!(
            Assets.load("icons/check.svg").ok().flatten().is_some(),
            "the Kit's own icons still load"
        );
    }
}
