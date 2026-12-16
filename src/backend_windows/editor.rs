#![allow(dead_code)]
use super::*;
use gpui_kit::component::{h_flex, v_flex};

#[derive(Clone)]
struct SceneEntry {
    id: u64,
    name: String,
    source: Option<Source>,
    visible: bool,
    display_device: Option<String>,
}

struct Scenes {
    scenes: Vec<SceneEntry>,
    active: usize,
    next_id: u64,
    renaming: bool,
}

pub(super) struct Editor {
    model: Scenes,
    rename_input: Entity<InputState>,
}

impl Editor {
    pub(super) fn new(
        display_device: Option<String>,
        window: &mut Window,
        cx: &mut Context<LivePanel>,
    ) -> Self {
        let rename_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("Nombre de la escena", "Scene name"))
        });
        cx.subscribe_in(&rename_input, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            model: Scenes::new(display_device),
            rename_input,
        }
    }
    pub(super) fn active_name(&self) -> String {
        self.model.active_name()
    }
    pub(super) fn capture(&self) -> Source {
        self.model.capture()
    }
}

impl Scenes {
    fn capture(&self) -> Source {
        let active = self.active();
        active
            .source
            .filter(|_| active.visible)
            .unwrap_or(Source::Blank)
    }
    fn new(display_device: Option<String>) -> Self {
        Self {
            scenes: vec![SceneEntry {
                id: 1,
                name: tr("Escena 1", "Scene 1").into(),
                source: Some(Source::Desktop),
                visible: true,
                display_device,
            }],
            active: 0,
            next_id: 2,
            renaming: false,
        }
    }

    pub(super) fn active_name(&self) -> String {
        self.scenes[self.active].name.clone()
    }

    fn active(&self) -> &SceneEntry {
        &self.scenes[self.active]
    }

    fn active_mut(&mut self) -> &mut SceneEntry {
        &mut self.scenes[self.active]
    }

    fn add_scene(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        let display_device = self.active().display_device.clone();
        self.scenes.push(SceneEntry {
            id,
            name: trf!("Escena {}", "Scene {}", self.scenes.len() + 1),
            source: None,
            visible: true,
            display_device,
        });
        self.active = self.scenes.len() - 1;
        self.renaming = false;
    }

    fn duplicate_scene(&mut self) {
        let mut copy = self.active().clone();
        copy.id = self.next_id;
        self.next_id += 1;
        copy.name = trf!("{} (copia)", "{} (copy)", copy.name);
        self.scenes.push(copy);
        self.active = self.scenes.len() - 1;
        self.renaming = false;
    }

    fn select(&mut self, id: u64) {
        if let Some(index) = self.scenes.iter().position(|scene| scene.id == id) {
            self.active = index;
            self.renaming = false;
        }
    }

    fn remove_scene(&mut self) {
        if self.scenes.len() <= 1 {
            return;
        }
        self.scenes.remove(self.active);
        self.active = self.active.min(self.scenes.len() - 1);
        self.renaming = false;
    }

    fn rename(&mut self, value: &str) {
        let name = value.trim().to_owned();
        if !name.is_empty() {
            self.active_mut().name = name;
        }
        self.renaming = false;
    }
}
impl Editor {
    fn rename_active(&mut self, cx: &App) {
        self.model.rename(&self.rename_input.read(cx).value());
    }
    fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<LivePanel>) {
        let name = self.active_name();
        self.rename_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.model.renaming = true;
        cx.notify();
    }
}

impl LivePanel {
    pub(super) fn scene_panels(&self, running: bool, cx: &mut Context<Self>) -> (Div, Div) {
        let weak = cx.entity().downgrade();
        let mut scenes = v_flex().gap_1();
        for scene in &self.editor.model.scenes {
            let id = scene.id;
            let selected = id == self.editor.model.active().id;
            let weak = weak.clone();
            scenes = scenes.child(
                Button::new(format!("scene-{id}"))
                    .w_full()
                    .label(scene.name.clone())
                    .when(selected, |button| button.primary())
                    .disabled(running)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| {
                            this.editor.model.select(id);
                            this.quality.display_device =
                                this.editor.model.active().display_device.clone();
                            this.save_settings(cx);
                            cx.notify();
                        })
                        .ok();
                    }),
            );
        }

        let add_weak = weak.clone();
        let duplicate_weak = weak.clone();
        let remove_weak = weak.clone();
        let rename_weak = weak.clone();
        let rename_controls = if self.editor.model.renaming {
            v_flex()
                .gap_1()
                .child(Input::new(&self.editor.rename_input).min_w_0())
                .child(
                    Button::new("scene-rename-save")
                        .w_full()
                        .label(tr("Guardar", "Save"))
                        .disabled(running)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editor.rename_active(cx);
                            cx.notify();
                        })),
                )
        } else {
            v_flex().gap_1().child(
                Button::new("scene-rename")
                    .w_full()
                    .label(tr("Renombrar", "Rename"))
                    .disabled(running)
                    .on_click(move |_, window, cx| {
                        rename_weak
                            .update(cx, |this, cx| this.editor.begin_rename(window, cx))
                            .ok();
                    }),
            )
        };
        let scene_body = v_flex()
            .gap_2()
            .child(scenes)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Button::new("scene-add")
                            .w_full()
                            .label(tr("Añadir", "Add"))
                            .disabled(running)
                            .on_click(move |_, _, cx| {
                                add_weak
                                    .update(cx, |this, cx| {
                                        this.editor.model.add_scene();
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new("scene-duplicate")
                            .w_full()
                            .label(tr("Duplicar", "Duplicate"))
                            .disabled(running)
                            .on_click(move |_, _, cx| {
                                duplicate_weak
                                    .update(cx, |this, cx| {
                                        this.editor.model.duplicate_scene();
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    ),
            )
            .child(rename_controls)
            .child(
                Button::new("scene-remove")
                    .w_full()
                    .label(tr("Eliminar escena", "Remove scene"))
                    .disabled(running || self.editor.model.scenes.len() <= 1)
                    .on_click(move |_, _, cx| {
                        remove_weak
                            .update(cx, |this, cx| {
                                this.editor.model.remove_scene();
                                this.quality.display_device =
                                    this.editor.model.active().display_device.clone();
                                this.save_settings(cx);

                                cx.notify();
                            })
                            .ok();
                    }),
            );

        let active = self.editor.model.active();
        let source_present = active.source.is_some();
        let visible = active.visible;
        let selected_source = active.source.unwrap_or(Source::Blank);
        let source_label = match selected_source {
            Source::Desktop => tr("Pantalla", "Display"),
            Source::Window => tr("Ventana", "Window"),
            Source::Camera => tr("Cámara", "Camera"),
            Source::Test => tr("Patrón de prueba", "Test pattern"),
            Source::Blank => tr("Vacío", "Blank"),
        };
        let weak = cx.entity().downgrade();
        let source_picker = Button::new("scene-source-kind")
            .w_full()
            .label(source_label)
            .dropdown_caret(true)
            .disabled(running)
            .dropdown_menu(move |mut menu, _, _| {
                for (source, label) in [
                    (Source::Desktop, tr("Pantalla", "Display")),
                    (Source::Test, tr("Patrón de prueba", "Test pattern")),
                ] {
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(selected_source == source)
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |this, cx| {
                                    this.editor.model.active_mut().source = Some(source);
                                    this.editor.model.active_mut().visible = true;

                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            });

        let selected_display = active.display_device.clone();
        let displays = self.displays.clone();
        let display_label = self
            .displays
            .iter()
            .find(|display| {
                selected_display
                    .as_ref()
                    .is_some_and(|name| name == &display.device_name)
            })
            .map(|display| {
                format!(
                    "{} · {}×{}",
                    display.device_name, display.width, display.height
                )
            })
            .unwrap_or_else(|| tr("Pantalla no disponible", "Display unavailable").into());
        let weak = cx.entity().downgrade();
        let display_picker = Button::new("scene-display")
            .w_full()
            .label(display_label)
            .dropdown_caret(true)
            .disabled(running || selected_source != Source::Desktop)
            .dropdown_menu(move |mut menu, _, _| {
                for display in &displays {
                    let weak = weak.clone();
                    let name = display.device_name.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!(
                            "{} · {}×{}{}",
                            name,
                            display.width,
                            display.height,
                            if display.primary {
                                tr(" (Principal)", " (Primary)")
                            } else {
                                ""
                            }
                        ))
                        .checked(selected_display.as_ref() == Some(&name))
                        .on_click(move |_, _, cx| {
                            weak.update(cx, |this, cx| {
                                this.editor.model.active_mut().display_device = Some(name.clone());
                                this.quality.display_device = Some(name.clone());
                                this.save_settings(cx);
                                cx.notify();
                            })
                            .ok();
                        }),
                    );
                }
                menu
            });

        let weak = cx.entity().downgrade();
        let source_actions = h_flex()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new("scene-source-visibility")
                    .flex_1()
                    .label(if visible {
                        tr("Ocultar", "Hide")
                    } else {
                        tr("Mostrar", "Show")
                    })
                    .disabled(running || !source_present)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| {
                            let visible = !this.editor.model.active().visible;
                            this.editor.model.active_mut().visible = visible;

                            cx.notify();
                        })
                        .ok();
                    }),
            )
            .child({
                let weak = cx.entity().downgrade();
                Button::new("scene-source-remove")
                    .flex_1()
                    .label(tr("Quitar", "Remove"))
                    .disabled(running || !source_present)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| {
                            this.editor.model.active_mut().source = None;
                            this.editor.model.active_mut().visible = false;

                            cx.notify();
                        })
                        .ok();
                    })
            });
        let add_source = {
            let weak = cx.entity().downgrade();
            Button::new("scene-source-add")
                .w_full()
                .label(tr("Añadir fuente", "Add source"))
                .disabled(running || source_present)
                .on_click(move |_, _, cx| {
                    weak.update(cx, |this, cx| {
                        this.editor.model.active_mut().source = Some(Source::Desktop);
                        this.editor.model.active_mut().visible = true;

                        cx.notify();
                    })
                    .ok();
                })
        };
        let source_body = v_flex()
            .gap_2()
            .child(source_picker)
            .child(display_picker)
            .child(if source_present {
                source_actions
            } else {
                h_flex().child(add_source)
            });

        (scene_body, source_body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Scenes, Source};
    #[test]
    fn removing_the_selected_scene_restores_the_previous_monitor_and_visibility() {
        let mut scenes = Scenes::new(Some("first".into()));
        scenes.active_mut().visible = false;
        scenes.duplicate_scene();
        scenes.active_mut().display_device = Some("second".into());
        scenes.active_mut().visible = true;
        assert_eq!(scenes.capture(), Source::Desktop);
        scenes.remove_scene();
        assert_eq!(scenes.capture(), Source::Blank);
        assert_eq!(scenes.active().display_device.as_deref(), Some("first"));
        scenes.add_scene();
        assert_eq!(scenes.capture(), Source::Blank);
        scenes.rename("  Studio  ");
        assert_eq!(scenes.active_name(), "Studio");
        scenes.select(1);
        assert_eq!(scenes.capture(), Source::Blank);
        scenes.remove_scene();
        scenes.remove_scene();
        assert_eq!(scenes.scenes.len(), 1);
    }
}
