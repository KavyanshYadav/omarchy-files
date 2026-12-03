use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use file_engine::{Cancellation, EntryKind, Snapshot};
use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, KeyBinding, ObjectFit, Render, RenderImage,
    WeakEntity, Window, actions, div, img, prelude::*, px, rgb, uniform_list,
};
use gpuikit::{
    DefaultIcons as Icons,
    elements::{button::button, command::CommandItem},
};

use super::gallery_image;
use crate::{
    browser::{Browser, decode_image, make_thumbnail},
    theme::DesktopStyle,
};

actions!(
    image_viewer,
    [
        Previous,
        Next,
        First,
        Last,
        Parent,
        Back,
        ToggleFolders,
        PickFolder
    ]
);

pub(crate) struct Gallery {
    pub focus: FocusHandle,
    directory: PathBuf,
    pictures: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    selected: usize,
    history: Vec<PathBuf>,
    folder_list: bool,
    loading: bool,
    navigation: u64,
    cancel: Option<Cancellation>,
    error: Option<String>,
    image: Option<(PathBuf, Arc<RenderImage>)>,
    image_error: Option<PathBuf>,
    decode_running: bool,
    thumbs: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    thumbs_running: bool,
    owner: WeakEntity<Browser>,
}

impl Gallery {
    pub fn bind(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("left", Previous, Some("ImageViewer")),
            KeyBinding::new("right", Next, Some("ImageViewer")),
            KeyBinding::new("h", Previous, Some("ImageViewer")),
            KeyBinding::new("l", Next, Some("ImageViewer")),
            KeyBinding::new("home", First, Some("ImageViewer")),
            KeyBinding::new("end", Last, Some("ImageViewer")),
            KeyBinding::new("backspace", Parent, Some("ImageViewer")),
            KeyBinding::new("alt-up", Parent, Some("ImageViewer")),
            KeyBinding::new("alt-left", Back, Some("ImageViewer")),
            KeyBinding::new("f", ToggleFolders, Some("ImageViewer")),
            KeyBinding::new("g", PickFolder, Some("ImageViewer")),
        ]);
    }

    pub fn new(
        directory: PathBuf,
        start: Option<PathBuf>,
        owner: WeakEntity<Browser>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut gallery = Self {
            focus: cx.focus_handle(),
            directory: directory.clone(),
            pictures: Vec::new(),
            folders: Vec::new(),
            selected: 0,
            history: Vec::new(),
            folder_list: true,
            loading: false,
            navigation: 0,
            cancel: None,
            error: None,
            image: None,
            image_error: None,
            decode_running: false,
            thumbs: HashMap::new(),
            thumbs_running: false,
            owner,
        };
        gallery.load(directory, start, false, cx);
        cx.on_release(|gallery, cx| {
            for image in gallery.take_images() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        gallery
    }

    pub(crate) fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        self.image
            .take()
            .map(|(_, image)| image)
            .into_iter()
            .chain(self.thumbs.drain().filter_map(|(_, image)| image))
            .collect()
    }

    fn load(
        &mut self,
        directory: PathBuf,
        start: Option<PathBuf>,
        push_history: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(cancel) = self.cancel.take() {
            cancel.request();
        }
        self.navigation += 1;
        self.loading = true;
        self.error = None;
        let revision = self.navigation;
        let cancel = Cancellation::default();
        self.cancel = Some(cancel.clone());
        let task = cx.background_executor().spawn(async move {
            let snapshot = Snapshot::scan(directory, &cancel)?;
            let parent = snapshot.directory().to_owned();
            let (mut pictures, mut folders) = (Vec::new(), Vec::new());
            for entry in snapshot.entries() {
                if entry.kind == EntryKind::Directory {
                    folders.push(parent.join(&entry.name));
                } else if entry.kind == EntryKind::File && gallery_image(Path::new(&entry.name)) {
                    pictures.push(parent.join(&entry.name));
                }
            }
            Ok::<_, std::io::Error>((parent, pictures, folders))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |gallery, cx| {
                if gallery.navigation != revision {
                    return;
                }
                gallery.loading = false;
                gallery.cancel = None;
                match result {
                    Ok((path, pictures, folders)) => {
                        if push_history && gallery.directory != path {
                            gallery.history.push(gallery.directory.clone());
                        }
                        gallery.directory = path;
                        gallery.pictures = pictures;
                        gallery.folders = folders;
                        gallery.selected = start
                            .as_ref()
                            .and_then(|start| {
                                gallery.pictures.iter().position(|path| path == start)
                            })
                            .unwrap_or(0);
                        gallery.image_error = None;
                        gallery.load_image(cx);
                        gallery.load_thumbs(cx);
                    }
                    Err(error) => gallery.error = Some(format!("Could not open folder. {error}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_image(&mut self, cx: &mut Context<Self>) {
        let path = self.pictures.get(self.selected).cloned();
        if self
            .image
            .as_ref()
            .is_some_and(|(shown, _)| Some(shown) != path.as_ref())
            && let Some((_, image)) = self.image.take()
        {
            cx.drop_image(image, None);
        }
        let Some(path) = path else {
            return;
        };
        if self.decode_running || self.image.is_some() || self.image_error.as_ref() == Some(&path) {
            return;
        }
        self.decode_running = true;
        let source = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { decode_picture(&source) });
        cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |gallery, cx| {
                gallery.decode_running = false;
                if gallery.pictures.get(gallery.selected) == Some(&path) {
                    if let Some(image) = image {
                        gallery.image = Some((path, image));
                    } else {
                        gallery.image_error = Some(path);
                    }
                } else {
                    gallery.load_image(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn strip(&self) -> std::ops::Range<usize> {
        let start = self
            .selected
            .saturating_sub(3)
            .min(self.pictures.len().saturating_sub(7));
        start..(start + 7).min(self.pictures.len())
    }

    fn load_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.thumbs_running {
            return;
        }
        let strip = self.strip();
        let missing: Vec<_> = self.pictures[strip.clone()]
            .iter()
            .filter(|path| !self.thumbs.contains_key(*path))
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        if self.thumbs.len() > 40 {
            self.thumbs.retain(|path, image| {
                let keep = self.pictures[strip.clone()].contains(path);
                if !keep && let Some(image) = image.take() {
                    cx.drop_image(image, None);
                }
                keep
            });
        }
        self.thumbs_running = true;
        let task = cx.background_executor().spawn(async move {
            missing
                .into_iter()
                .map(|path| {
                    let image = make_thumbnail(&path);
                    (path, image)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let new = task.await;
            let _ = this.update(cx, |gallery, cx| {
                gallery.thumbs_running = false;
                gallery.thumbs.extend(new);
                gallery.load_thumbs(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index.min(self.pictures.len().saturating_sub(1));
        self.load_image(cx);
        self.load_thumbs(cx);
        cx.notify();
    }

    fn parent(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.directory.parent() {
            self.load(path.to_owned(), None, true, cx);
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.history.pop() {
            self.load(path, None, false, cx);
        }
    }

    fn pick_folder(&self, window: &mut Window, cx: &mut Context<Self>) {
        let gallery = cx.weak_entity();
        let parent = self
            .directory
            .parent()
            .map(|path| (String::from("Go to parent folder"), path.to_owned()));
        let items = parent
            .into_iter()
            .chain(
                self.folders
                    .iter()
                    .cloned()
                    .map(|path| (display_name(&path), path)),
            )
            .map(|(label, path)| {
                let gallery = gallery.clone();
                CommandItem::new(label)
                    .subtitle(path.display().to_string())
                    .on_run(move |window, cx| {
                        let _ = gallery.update(cx, |gallery, cx| {
                            gallery.focus.focus(window, cx);
                            gallery.load(path.clone(), None, true, cx);
                        });
                    })
            })
            .collect();
        let _ = self
            .owner
            .update(cx, |browser, cx| browser.show_palette(items, window, cx));
    }

    fn folders(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let style = cx.global::<DesktopStyle>().clone();
        let entity = cx.entity();
        div()
            .w(px(if compact { 136. } else { 197. }))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(style.rail))
            .border_r_1()
            .border_color(rgb(style.line))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(style.muted))
                    .child("Subfolders"),
            )
            .when(self.folders.is_empty(), |el| {
                el.child(
                    div()
                        .px_3()
                        .text_xs()
                        .text_color(rgb(style.muted))
                        .child("No subfolders"),
                )
            })
            .when(!self.folders.is_empty(), |el| {
                el.child(
                    uniform_list(
                        "image-viewer-folders",
                        self.folders.len(),
                        move |range, _, cx| {
                            let gallery = entity.read(cx);
                            range
                                .filter_map(|index| {
                                    let path = gallery.folders.get(index)?.clone();
                                    let name = display_name(&path);
                                    let owner = entity.clone();
                                    Some(
                                        div()
                                            .id(("gallery-subfolder", index))
                                            .flex()
                                            .items_center()
                                            .px_3()
                                            .gap_2()
                                            .h(px(33.))
                                            .cursor_pointer()
                                            .hover(|el| el.bg(rgb(style.hover)))
                                            .child(
                                                Icons::archive()
                                                    .size(px(15.))
                                                    .flex_none()
                                                    .text_color(rgb(style.accent)),
                                            )
                                            .child(div().truncate().child(name))
                                            .on_click(move |_, window, cx| {
                                                owner.update(cx, |gallery, cx| {
                                                    gallery.focus.focus(window, cx);
                                                    gallery.load(path.clone(), None, true, cx);
                                                })
                                            }),
                                    )
                                })
                                .collect()
                        },
                    )
                    .flex_1()
                    .min_h_0(),
                )
            })
            .into_any_element()
    }
}

impl Drop for Gallery {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.request();
        }
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let compact = f32::from(window.viewport_size().width) < 820.;
        let owner = self.owner.clone();
        let folder = self.directory.clone();
        let children = self
            .directory
            .ancestors()
            .take(if compact { 2 } else { 4 })
            .collect::<Vec<_>>();
        let selected = self.pictures.get(self.selected);
        let displayed = if self.loading {
            "Opening folder…"
        } else if self.pictures.is_empty() {
            "No supported images in this folder"
        } else if selected.is_some() && self.image_error.as_ref() == selected {
            "Could not read this image"
        } else {
            "Loading image…"
        };
        div()
            .id("image-viewer")
            .track_focus(&self.focus)
            .key_context("ImageViewer")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .on_action(cx.listener(|this, _: &Previous, _, cx| {
                this.select(this.selected.saturating_sub(1), cx)
            }))
            .on_action(
                cx.listener(|this, _: &Next, _, cx| {
                    this.select(this.selected.saturating_add(1), cx)
                }),
            )
            .on_action(cx.listener(|this, _: &First, _, cx| this.select(0, cx)))
            .on_action(cx.listener(|this, _: &Last, _, cx| {
                this.select(this.pictures.len().saturating_sub(1), cx)
            }))
            .on_action(cx.listener(|this, _: &Parent, _, cx| this.parent(cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.back(cx)))
            .on_action(cx.listener(|this, _: &PickFolder, window, cx| this.pick_folder(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleFolders, _, cx| {
                this.folder_list = !this.folder_list;
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .p_2()
                    .bg(rgb(style.rail))
                    .border_b_1()
                    .border_color(rgb(style.line))
                    .child(
                        button("gallery-back", "Back")
                            .disabled(self.history.is_empty())
                            .on_click(cx.listener(|gallery, _, _, cx| gallery.back(cx))),
                    )
                    .child(
                        button("gallery-up", "Up")
                            .disabled(self.directory.parent().is_none())
                            .on_click(cx.listener(|gallery, _, _, cx| gallery.parent(cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .overflow_hidden()
                            .children(children.into_iter().rev().enumerate().map(
                                |(index, path)| {
                                    let path = path.to_owned();
                                    let current = path == self.directory;
                                    let name = display_name(&path);
                                    div()
                                        .id(("gallery-crumb", index))
                                        .px_2()
                                        .py_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(if current {
                                            style.ink
                                        } else {
                                            style.muted
                                        }))
                                        .when(!current, |el| {
                                            el.cursor_pointer()
                                                .hover(|el| el.bg(rgb(style.hover)))
                                                .on_click(cx.listener(move |gallery, _, _, cx| {
                                                    gallery.load(path.clone(), None, true, cx)
                                                }))
                                        })
                                        .child(name)
                                },
                            )),
                    )
                    .child(button("gallery-find-folder", "Find folder…").on_click(
                        cx.listener(|gallery, _, window, cx| gallery.pick_folder(window, cx)),
                    ))
                    .child(
                        button(
                            "gallery-toggle-folders",
                            if self.folder_list {
                                "Hide folders"
                            } else {
                                "Folders"
                            },
                        )
                        .on_click(cx.listener(|gallery, _, _, cx| {
                            gallery.folder_list = !gallery.folder_list;
                            cx.notify();
                        })),
                    )
                    .child(button("gallery-show-in-files", "Open in Files").on_click(
                        move |_, window, cx| {
                            let _ = owner.update(cx, |browser, cx| {
                                browser.add_tab_at(folder.clone(), window, cx)
                            });
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(self.folder_list, |el| el.child(self.folders(compact, cx)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .p_2()
                                    .bg(rgb(0x111316))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(|gallery, _, window, cx| {
                                            gallery.focus.focus(window, cx)
                                        }),
                                    )
                                    .when_some(
                                        self.image.as_ref().map(|(_, image)| image.clone()),
                                        |el, image| {
                                            el.child(
                                                img(image)
                                                    .size_full()
                                                    .object_fit(ObjectFit::Contain),
                                            )
                                        },
                                    )
                                    .when(self.image.is_none(), |el| {
                                        el.child(
                                            div().p_3().text_color(rgb(0xc5c9cf)).child(displayed),
                                        )
                                    }),
                            )
                            .when_some(self.error.clone(), |el, error| {
                                el.child(div().p_2().text_color(rgb(style.error)).child(error))
                            })
                            .when_some(selected.map(|path| display_name(path)), |el, name| {
                                el.child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .items_center()
                                        .px_3()
                                        .py_2()
                                        .gap_2()
                                        .child(
                                            div()
                                                .truncate()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(name),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_xs()
                                                .text_color(rgb(style.muted))
                                                .child(format!(
                                                    "{} / {}",
                                                    self.selected + 1,
                                                    self.pictures.len()
                                                )),
                                        ),
                                )
                            })
                            .when(!self.pictures.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .p_2()
                                        .bg(rgb(style.rail))
                                        .border_t_1()
                                        .border_color(rgb(style.line))
                                        .child(
                                            button("gallery-previous", "‹")
                                                .disabled(self.selected == 0)
                                                .on_click(cx.listener(|gallery, _, _, cx| {
                                                    gallery.select(
                                                        gallery.selected.saturating_sub(1),
                                                        cx,
                                                    )
                                                })),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .justify_center()
                                                .gap_1()
                                                .overflow_hidden()
                                                .children(self.strip().map(|index| {
                                                    let path = &self.pictures[index];
                                                    let frame = self
                                                        .thumbs
                                                        .get(path)
                                                        .and_then(|frame| frame.clone());
                                                    div()
                                                        .id(("gallery-frame", index))
                                                        .h(px(if compact { 45. } else { 64. }))
                                                        .flex_1()
                                                        .min_w(px(4.))
                                                        .max_w(px(92.))
                                                        .rounded(px(4.))
                                                        .p(px(2.))
                                                        .overflow_hidden()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .bg(rgb(if index == self.selected {
                                                            style.accent
                                                        } else {
                                                            style.surface
                                                        }))
                                                        .hover(|el| el.opacity(0.8))
                                                        .cursor_pointer()
                                                        .tooltip(
                                                            gpuikit::elements::tooltip::tooltip(
                                                                display_name(path),
                                                            ),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |gallery, _, window, cx| {
                                                                gallery.focus.focus(window, cx);
                                                                gallery.select(index, cx);
                                                            },
                                                        ))
                                                        .when_some(frame.clone(), |el, frame| {
                                                            el.child(
                                                                img(frame)
                                                                    .size_full()
                                                                    .object_fit(ObjectFit::Contain),
                                                            )
                                                        })
                                                        .when(frame.is_none(), |el| {
                                                            el.child(
                                                                Icons::image()
                                                                    .size(px(16.))
                                                                    .text_color(rgb(style.muted)),
                                                            )
                                                        })
                                                })),
                                        )
                                        .child(
                                            button("gallery-next", "›")
                                                .disabled(self.selected + 1 >= self.pictures.len())
                                                .on_click(cx.listener(|gallery, _, _, cx| {
                                                    gallery.select(gallery.selected + 1, cx)
                                                })),
                                        ),
                                )
                            }),
                    ),
            )
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn decode_picture(path: &Path) -> Option<Arc<RenderImage>> {
    let image = decode_image(path).ok()?;
    let image = if image.width() > 2560 || image.height() > 1600 {
        image.thumbnail(2560, 1600)
    } else {
        image
    };
    let mut buffer = image.into_rgba8();
    for pixel in buffer.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}
