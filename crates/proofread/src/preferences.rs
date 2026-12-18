use std::path::PathBuf;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use proofread_preferences::{Files, Key, Preferences, Problem};

/// The settings every window of this process runs with.
pub struct AppPreferences {
    layers: Preferences,
    stale: bool,
    /// The one reader and writer: a read that began before a save could put the
    /// older value back.
    work: Option<Task<()>>,
    save_problem: Option<Problem>,
}

struct Shared(Entity<AppPreferences>);

impl Global for Shared {}

impl AppPreferences {
    /// Without a directory nothing is read or saved.
    pub(crate) fn shared(directory: Option<PathBuf>, cx: &mut App) -> Entity<Self> {
        let files = directory.map(|directory| Files::in_directory(&directory));
        if let Some(Shared(open)) = cx.try_global::<Shared>()
            && open.read(cx).layers.files() == files.as_ref()
        {
            let open = open.clone();
            open.update(cx, Self::reload);
            return open;
        }
        let opened = cx.new(|_| Self {
            layers: Preferences::open(files),
            stale: false,
            work: None,
            save_problem: None,
        });
        cx.set_global(Shared(opened.clone()));
        opened
    }

    pub fn layers(&self) -> &Preferences {
        &self.layers
    }

    pub fn get<T>(&self, key: &Key<T>) -> T {
        self.layers.get(key)
    }

    /// Why the last change was undone, if it could not be saved.
    pub fn save_problem(&self) -> Option<&Problem> {
        self.save_problem.as_ref()
    }

    pub fn set<T>(&mut self, key: &Key<T>, value: &T, cx: &mut Context<Self>) {
        self.layers.set(key, value);
        self.changed(cx);
    }

    pub fn reset<T>(&mut self, key: &Key<T>, cx: &mut Context<Self>) {
        self.layers.reset(key);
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
