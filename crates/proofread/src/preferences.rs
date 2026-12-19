use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::{App, AppContext as _, Context, Entity, Task};
use proofread_extensions::{PluginEntry, SettingValues};
use proofread_preferences::{
    CODE_FONT, CODE_SIZE, Files, INTERFACE_SIZE, Keeping, Key, Preferences, Problem, Theme,
    plugin_on,
};
use proofread_theme::Appearance;

#[derive(Clone, Copy)]
pub(crate) enum Zoom {
    In,
    Out,
    Reset,
}

pub(crate) fn appearance(theme: Theme) -> Appearance {
    match theme {
        Theme::System => Appearance::System,
        Theme::Light => Appearance::Light,
        Theme::Dark => Appearance::Dark,
    }
}

/// How large the interface is, and what its code is set in.
pub(crate) struct TextChoices {
    interface_size: u16,
    code_font: String,
    code_size: u16,
}

impl TextChoices {
    pub(crate) fn apply(&self, cx: &mut App) {
        proofread_theme::set_zoom(self.interface_size, cx);
        proofread_theme::set_code_text(&self.code_font, self.code_size, cx);
    }
}

pub struct AppPreferences {
    layers: Preferences,
    stale: bool,
    /// The one reader and writer: a read that began before a save could put the
    /// older value back.
    work: Option<Task<()>>,
    save_problem: Option<Problem>,
}

impl AppPreferences {
    /// Without a directory nothing is read or saved.
    pub(crate) fn open(directory: Option<PathBuf>, cx: &mut App) -> Entity<Self> {
        let files = directory.map(|directory| Files::in_directory(&directory));
        cx.new(|_| Self {
            layers: Preferences::open(files),
            stale: false,
            work: None,
            save_problem: None,
        })
    }

    pub fn layers(&self) -> &Preferences {
        &self.layers
    }

    pub fn get<T>(&self, key: &Key<T>) -> T {
        self.layers.get(key)
    }

    pub(crate) fn text(&self) -> TextChoices {
        TextChoices {
            interface_size: self.get(&INTERFACE_SIZE),
            code_font: self.get(&CODE_FONT),
            code_size: self.get(&CODE_SIZE),
        }
    }

    /// The interface's size is the zoom: the keys change the setting.
    pub(crate) fn zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        let size = match zoom {
            Zoom::In => proofread_theme::larger_zoom(cx),
            Zoom::Out => proofread_theme::smaller_zoom(cx),
            Zoom::Reset => match self.layers.standing(&INTERFACE_SIZE).keeping {
                Keeping::Saved => return self.reset(&INTERFACE_SIZE, cx),
                _ => Some(proofread_theme::NORMAL_ZOOM),
            },
        };
        if let Some(size) = size {
            self.set(&INTERFACE_SIZE, &size, cx);
        }
    }

    /// Why the last change was undone, if it could not be saved.
    pub fn save_problem(&self) -> Option<&Problem> {
        self.save_problem.as_ref()
    }

    /// The reviewer was told of it.
    pub(crate) fn forget_save_problem(&mut self, cx: &mut Context<Self>) {
        if self.save_problem.take().is_some() {
            cx.notify();
        }
    }

    pub fn set<T>(&mut self, key: &Key<T>, value: &T, cx: &mut Context<Self>) {
        self.layers.set(key, value);
        self.changed(cx);
    }

    pub fn reset<T>(&mut self, key: &Key<T>, cx: &mut Context<Self>) {
        self.layers.reset(key);
        self.changed(cx);
    }

    /// Takes up what the plugins declare now, and tells what each would read.
    pub(crate) fn plugin_values(
        &mut self,
        plugins: &[PluginEntry],
        cx: &mut Context<Self>,
    ) -> BTreeMap<String, SettingValues> {
        let declared = plugins
            .iter()
            .map(|entry| (entry.id().to_owned(), entry.settings().clone()));
        if self.layers.declare(declared.collect()) {
            cx.notify();
        }
        let values_of =
            |entry: &PluginEntry| (entry.id().to_owned(), self.layers.plugin_values(entry.id()));
        plugins.iter().map(values_of).collect()
    }

    pub(crate) fn forget_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.layers.reset(&plugin_on(id));
        self.layers.forget_plugin_settings(id);
        self.changed(cx);
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        self.start_work(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.save_problem = None;
        cx.notify();
        self.start_work(cx);
    }

    fn start_work(&mut self, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        if let Some(save) = self.layers.next_save() {
            self.work = Some(cx.spawn(async move |this, cx| {
                let written = cx.background_spawn(async move { save.run() }).await;
                this.update(cx, |this, cx| {
                    this.save_problem = this.layers.finish_save(written).err();
                    cx.notify();
                    this.finish_work(cx);
                })
                .ok();
            }));
        } else if std::mem::take(&mut self.stale)
            && let Some(files) = self.layers.files().cloned()
        {
            self.work = Some(cx.spawn(async move |this, cx| {
                let reading = cx.background_spawn(async move { files.read() }).await;
                this.update(cx, |this, cx| {
                    if this.layers.reload(reading) {
                        cx.notify();
                    }
                    this.finish_work(cx);
                })
                .ok();
            }));
        }
    }

    fn finish_work(&mut self, cx: &mut Context<Self>) {
        self.work = None;
        self.start_work(cx);
    }
}
