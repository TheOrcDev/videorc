//! The camera's inspector (`layout-tab.tsx` `CameraInspector` 1462-1770;
//! P556–P573) and its Background section (`camera-background-section.tsx`;
//! P574–P585): the name section with Visible in scene and Reset camera
//! settings, Background, Placement, Lens and Camera look. The view is the
//! core's (`inspector_view`'s camera rows, `background_section_view`).

use std::rc::Rc;

use crate::app::a11y_disabled::A11yDisabledExt as _;

use crate::app::bundled_backgrounds::camera_images;
use gpui::{
    AnyElement, Context, KeyDownEvent, Role, ScrollHandle, SharedString, Toggled, Window, div,
    point, prelude::*, px,
};
use serde_json::json;
use videorc_app_core::cameras::copy as cameras_copy;
use videorc_app_core::editor::inspector::{
    InspectorSelection, InspectorView, camera_shape_patch, copy as inspector_copy,
    show_whole_picture_patch,
};
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::camera_background_art::{Art, choice_art};
use videorc_app_core::studio::camera_background_view::{
    BLUR_STRENGTH_LABEL, BackgroundSectionView, CHOOSE_IMAGE_DESCRIPTION, CHOOSE_IMAGE_EMPTY,
    CHOOSE_IMAGE_LABEL, CHOOSE_IMAGE_TITLE, Choice, ChoiceId, ChoicesInput, DONE_LABEL, KEY_EDGES,
    OPEN_IMAGES_LABEL, background_for_choice, choices, effects_lock, key_edges_of, key_edges_set,
};
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::chrome::focus_ring;
use videorc_kit::dialog::{Dialog, DialogSize};
use videorc_kit::empty::Empty;
use videorc_kit::icon::IconName;
use videorc_kit::label::Label;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::section_label::SectionLabel;
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::settings_row::SettingsRow;
use videorc_kit::switch::Switch;
use videorc_kit::theme;
use videorc_kit::tokens::{Theme, radius};
use videorc_protocol::SceneSourceKind;

use super::controls::{Field, Knob};
use super::editor::copy;
use super::inspector::{adjust_icon, meta_line, meta_line_id};
use super::model::copy as list_copy;
use super::{SceneNavigate, ScenePage};
use crate::screens::studio::background::{image_tiles, tile_card, tile_label};

/// What a camera row's pick does.
type Pick = fn(&ScenePage, &str);

/// A labelled camera row: its options (value, words), the checked one and
/// what a pick does.
struct Row {
    id: &'static str,
    label: &'static str,
    options: &'static [(&'static str, &'static str)],
    checked: Option<usize>,
    pick: Pick,
    /// `w-fit` (Electron's default): the track hugs its words (Fit); the
    /// placement rows are `w-full`.
    fit: bool,
}

/// One background tile.
struct Tile {
    id: SharedString,
    label: SharedString,
    selected: bool,
    disabled: bool,
    disabled_reason: Option<SharedString>,
    /// Its picture (the Orc over the pick's layer); none for Choose image…,
    /// which shows the image icon.
    art: Option<Art>,
    /// The tile Background settings focuses (the chosen one, else the
    /// first that can be chosen).
    focus: bool,
}

fn pick_split(page: &ScenePage, value: &str) {
    page.apply_camera_preset("sideBySideSplit", value);
}

fn pick_side(page: &ScenePage, value: &str) {
    page.apply_camera_preset("sideBySideCameraSide", value);
}

fn pick_corner(page: &ScenePage, value: &str) {
    page.apply_camera_preset("cameraCorner", value);
}

fn pick_size(page: &ScenePage, value: &str) {
    page.apply_camera_preset("cameraSize", value);
}

/// `applyLayoutPatch(cameraShapePatch(shape))`: Rounded is a rounded square.
fn pick_shape(page: &ScenePage, value: &str) {
    page.apply_layout_patch(camera_shape_patch(value));
}

fn pick_aspect(page: &ScenePage, value: &str) {
    page.patch_layout("cameraAspect", json!(value));
}

fn pick_fit(page: &ScenePage, value: &str) {
    page.patch_layout("cameraFit", json!(value));
}

/// The vertical camera-only scene's Framing (portrait camera plan, Slice 2).
fn pick_framing(page: &ScenePage, value: &str) {
    page.patch_layout("verticalCameraFraming", json!(value));
}

impl ScenePage {
    /// A labelled `SegmentedControl` (`Field` + `FieldLabel`).
    fn camera_row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity().downgrade();
        let Row {
            id,
            label,
            options,
            checked,
            pick,
            fit,
        } = row;
        let mut control = SegmentedControl::new(id)
            .accessibility_label(label)
            .fit(fit)
            .value(
                checked
                    .and_then(|index| options.get(index))
                    .map(|(value, _)| *value),
            )
            .on_change(move |value, _, cx| {
                let _ = page.update(cx, |page, _| pick(page, &value));
            });
        for (value, words) in options {
            control = control.option(Segment::new(*value, *words));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .min_w_0()
            .child(Label::new(label))
            .child(control)
            .into_any_element()
    }

    /// The camera's sections in order: name, Background, Placement, Lens,
    /// Camera look.
    pub(super) fn camera_sections(
        &mut self,
        view: &InspectorView,
        inspector_scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = theme::resolve(None, window, cx);
        let mut sections = Vec::new();

        // P544, P556: the name section.
        sections.push(
            PanelSection::new("scene-camera-section")
                .icon(adjust_icon(t))
                .title(view.title.clone())
                .children(self.visibility_row(view, cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            Button::new("scene-camera-reset")
                                .icon(IconName::ArrowCounterClockwise)
                                .label(inspector_copy::CAMERA_RESET_LABEL)
                                .size(ButtonSize::Xs)
                                .variant(ButtonVariant::Outline)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.controls.camera_reset.open(window, cx);
                                    cx.notify();
                                })),
                        )
                        .children(self.remove_camera_button(cx)),
                )
                .into_any_element(),
        );

        // P574–P585.
        if let Some(background) = self.editor.background.clone() {
            sections.push(self.background_section(&background, t, inspector_scroll, window, cx));
        }

        // P557–P566: Placement.
        if let Some(placement) = view.placement.clone() {
            let rows = placement.camera.clone().unwrap_or_default();
            let mut section = PanelSection::new("scene-camera-placement")
                .title(copy::PLACEMENT)
                .heading_level(3);
            if let Some(description) = placement.description.clone() {
                section = section.description_text(description);
            }
            if let Some(split) = rows.split {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-split",
                        label: copy::SPLIT,
                        options: &copy::SPLITS,
                        checked: Some(split),
                        pick: pick_split,
                        fit: false,
                    },
                    cx,
                ));
            }
            if let Some(side) = rows.side {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-side",
                        label: copy::CAMERA_SIDE,
                        options: &copy::SIDES,
                        checked: Some(side),
                        pick: pick_side,
                        fit: false,
                    },
                    cx,
                ));
            }
            if let Some(corner) = rows.corner {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-corner",
                        label: copy::CORNER,
                        options: &copy::CORNERS,
                        checked: corner,
                        pick: pick_corner,
                        fit: false,
                    },
                    cx,
                ));
            }
            // TODO(kit): Size and Shape side by side from 540 px of
            // inspector width (`SCENE_INSPECTOR_PAIR`).
            if let Some(size) = rows.size {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-size",
                        label: copy::SIZE,
                        options: &copy::SIZES,
                        checked: Some(size),
                        pick: pick_size,
                        fit: false,
                    },
                    cx,
                ));
            }
            if let Some(shape) = rows.shape {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-shape",
                        label: copy::SHAPE,
                        options: &copy::SHAPES,
                        checked: Some(shape),
                        pick: pick_shape,
                        fit: false,
                    },
                    cx,
                ));
            }
            if rows.radius.is_some() {
                section = section.child(self.knob_row(
                    Knob::CornerRadius,
                    copy::CORNER_RADIUS,
                    false,
                    None,
                    cx,
                ));
            }
            if let Some((aspect, crops)) = rows.aspect {
                section = section
                    .child(self.camera_row(
                        Row {
                            id: "scene-camera-aspect",
                            label: copy::ASPECT,
                            options: &copy::ASPECTS,
                            checked: Some(aspect),
                            pick: pick_aspect,
                            fit: false,
                        },
                        cx,
                    ))
                    .children(crops.then(|| meta_line(copy::ASPECT_CROPS, t)));
            }
            if rows.margin.is_some() {
                section = section.child(self.knob_row(Knob::Margin, copy::MARGIN, false, None, cx));
            }
            if let Some(fields) = &placement.fields {
                section = section.child(self.transform_fields(fields, t, cx));
            }
            sections.push(section.into_any_element());
        }

        // P567–P573: Lens and Camera look.
        if let Some(lens) = view.lens.clone() {
            let mut section = PanelSection::new("scene-camera-lens")
                .title(copy::LENS)
                .heading_level(3);
            if let Some(description) = lens.description {
                section = section.description_text(description);
            }
            // Portrait camera plan, Slice 3: a landscape camera cropped to
            // its middle third, with the one-click way to show all of it.
            if lens.landscape_hint {
                let show_page = cx.entity().downgrade();
                section = section.child(
                    Alert::new("scene-camera-landscape-hint")
                        .variant(AlertVariant::Default)
                        .title(inspector_copy::LANDSCAPE_CAMERA_HINT)
                        .action(
                            Button::new("scene-camera-show-whole-picture")
                                .label(inspector_copy::SHOW_WHOLE_PICTURE)
                                .size(ButtonSize::Xs)
                                .variant(ButtonVariant::Outline)
                                .on_click(move |_, _, cx| {
                                    let _ = show_page.update(cx, |page, _| {
                                        page.apply_layout_patch(show_whole_picture_patch())
                                    });
                                }),
                        ),
                );
            }
            if let Some(fit) = lens.fit {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-fit",
                        label: copy::FIT,
                        options: &copy::FITS,
                        checked: Some(fit),
                        pick: pick_fit,
                        fit: true,
                    },
                    cx,
                ));
            }
            if let Some(framing) = lens.framing {
                section = section.child(self.camera_row(
                    Row {
                        id: "scene-camera-framing",
                        label: inspector_copy::FRAMING,
                        options: &inspector_copy::FRAMINGS,
                        checked: Some(framing),
                        pick: pick_framing,
                        fit: true,
                    },
                    cx,
                ));
            }
            let mirror_page = cx.entity().downgrade();
            section = section
                .child(
                    SettingsRow::new("scene-camera-mirror", copy::MIRROR_CAMERA)
                        .flush(true)
                        .child(
                            Switch::new("scene-camera-mirror-switch")
                                .accessibility_label(copy::MIRROR_CAMERA)
                                .checked(lens.mirror)
                                .on_change(move |on, _, cx| {
                                    let _ = mirror_page.update(cx, |page, _| {
                                        page.patch_layout("cameraMirror", json!(on))
                                    });
                                }),
                        ),
                )
                .child(self.knob_row(Knob::CameraZoom, copy::ZOOM, false, None, cx))
                .child(self.knob_row(Knob::PanX, copy::PAN_X, false, None, cx))
                .child(self.knob_row(Knob::PanY, copy::PAN_Y, false, None, cx));
            sections.push(section.into_any_element());

            let disabled = lens.look_reason.is_some();
            sections.push(
                PanelSection::new("scene-camera-look")
                    .title(copy::CAMERA_LOOK)
                    .heading_level(3)
                    .description_text(copy::CAMERA_LOOK_DESCRIPTION)
                    .action(
                        Button::new("scene-camera-look-reset")
                            .label(copy::RESET)
                            .accessibility_label(copy::RESET_CAMERA_LOOK)
                            .size(ButtonSize::Xs)
                            .variant(ButtonVariant::Outline)
                            .disabled(!lens.look_reset_enabled)
                            .on_click(cx.listener(|this, _, _, cx| this.reset_camera_look(cx))),
                    )
                    .child(self.knob_row(Knob::Brightness, copy::BRIGHTNESS, disabled, None, cx))
                    .child(self.knob_row(Knob::Contrast, copy::CONTRAST, disabled, None, cx))
                    .child(self.knob_row(Knob::Saturation, copy::SATURATION, disabled, None, cx))
                    .children(
                        lens.look_reason
                            .map(|reason| meta_line_id("scene-camera-look-reason", reason, t)),
                    )
                    .into_any_element(),
            );
        }
        sections
    }

    /// Plan 279 M6: takes an added camera off the Freeform canvas.
    fn remove_camera_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let camera = self.editor.other_camera.clone()?;
        if !self.model.layout.freeform {
            return None;
        }
        Some(
            Button::new("scene-camera-remove")
                .icon(IconName::Trash)
                .label(cameras_copy::REMOVE_CAMERA)
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(move |this, _, _, _| {
                    let (studio, camera) = (this.studio.clone(), camera.clone());
                    this.run(async move {
                        studio.remove_camera_from_canvas(&camera).await;
                    });
                })),
        )
    }

    /// One background tile (`camera-background-tiles.tsx`): the kit's
    /// `MediaCard` with the Orc art and its name under it, exposed to
    /// AccessKit as a radio tile (or button for Choose image…) and reachable
    /// by Tab, Arrow keys, Enter and Space.
    fn background_tile(
        &self,
        tile: Tile,
        t: &Theme,
        window: &mut Window,
        on_pick: impl Fn(&mut ScenePage, &mut Window, &mut Context<ScenePage>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Tile {
            id,
            label,
            selected,
            disabled,
            disabled_reason,
            art,
            focus,
        } = tile;
        let choose = art.is_none();
        let ring = focus_ring(t);
        let focus_handle = if focus {
            self.background_focus.clone()
        } else {
            let focus_id = SharedString::from(format!("{id}-focus"));
            window
                .use_keyed_state(focus_id, cx, |_, cx| cx.focus_handle().tab_stop(true))
                .read(cx)
                .clone()
        };
        let focused = !disabled && focus_handle.is_focused(window);
        let picture = div()
            .id(SharedString::from(format!("{id}-picture")))
            .w_full()
            .rounded(px(radius::ROW))
            .when(focused, move |style| style.shadow(vec![ring]))
            .child(tile_card(
                SharedString::from(format!("{id}-card")),
                art.as_ref(),
                selected,
                disabled,
                id.clone(),
                t,
            ));
        let mut tile = div()
            .id(id.clone())
            .role(if choose {
                Role::Button
            } else {
                Role::RadioButton
            })
            .aria_label(label.clone())
            .when(!choose, |el| {
                el.aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
            })
            .when_some(disabled_reason, |el, reason| el.aria_description(reason))
            .group(id.clone())
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w_0()
            .rounded(px(radius::ROW))
            .child(picture)
            .child(tile_label(label, selected, disabled, choose, t));
        if !disabled {
            let on_pick = Rc::new(on_pick);
            let on_key = on_pick.clone();
            tile = tile
                .track_focus(&focus_handle)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| on_pick(this, window, cx)))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if event.keystroke.modifiers.number_of_modifiers() != 0 {
                        return;
                    }
                    if key == "enter" || key == "space" {
                        cx.stop_propagation();
                        on_key(this, window, cx);
                    } else if !choose
                        && (key == "left" || key == "up" || key == "right" || key == "down")
                    {
                        let step: isize = if key == "left" || key == "up" { -1 } else { 1 };
                        this.step_background_choice(step, cx);
                        window.focus(&this.background_focus, cx);
                        cx.stop_propagation();
                    }
                }));
        }
        // A tile that can't be picked (no camera, a room open, or no effects
        // on this platform yet) reads as disabled, with why as its description.
        tile.a11y_disabled(disabled).into_any_element()
    }

    /// Moves the active background choice by `step` across enabled choices
    /// for Arrow-key radio navigation.
    fn step_background_choice(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(view) = self.editor.background.as_ref() else {
            return;
        };
        let enabled: Vec<ChoiceId> = view
            .tiles
            .iter()
            .filter(|choice| choice.disabled_reason.is_none())
            .map(|choice| choice.id.clone())
            .collect();
        if enabled.is_empty() {
            return;
        }
        let current = view
            .selected
            .as_ref()
            .and_then(|sel| enabled.iter().position(|id| id == sel))
            .unwrap_or(0);
        let len = enabled.len() as isize;
        let next = ((current as isize + step).rem_euclid(len)) as usize;
        let pick = enabled[next].clone();
        self.choose_background(&pick, cx);
    }

    /// P574–P585: the camera's Background.
    fn background_section(
        &self,
        view: &BackgroundSectionView,
        t: &Theme,
        inspector_scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Off, the blurs and the pictures; Choose image…; the screens.
        let (screens, others): (Vec<&Choice>, Vec<&Choice>) = view
            .tiles
            .iter()
            .partition(|choice| matches!(choice.id, ChoiceId::Green | ChoiceId::Blue));
        let mut grid = div()
            .id("scene-background-tiles")
            .role(Role::RadioGroup)
            .aria_label(view.label)
            .grid()
            .grid_cols(4)
            .gap(px(6.));
        // The pick that takes focus: the chosen tile, else the first one
        // that can be chosen (`[role="radio"][tabindex="0"]`).
        let focus_id = view
            .selected
            .clone()
            .filter(|id| {
                others
                    .iter()
                    .chain(&screens)
                    .any(|choice| &choice.id == id && choice.disabled_reason.is_none())
            })
            .or_else(|| {
                others
                    .iter()
                    .chain(&screens)
                    .find(|choice| choice.disabled_reason.is_none())
                    .map(|choice| choice.id.clone())
            });
        let tile = |page: &ScenePage,
                    choice: &Choice,
                    window: &mut Window,
                    cx: &mut Context<ScenePage>| {
            let id = choice.id.clone();
            page.background_tile(
                Tile {
                    id: SharedString::from(format!("scene-background-{}", choice.id.as_string())),
                    label: SharedString::from(choice.label.clone()),
                    selected: view.selected.as_ref() == Some(&choice.id),
                    disabled: choice.disabled_reason.is_some(),
                    disabled_reason: choice.disabled_reason.map(SharedString::from),
                    art: Some(choice_art(&choice.id, choice.picture.as_deref())),
                    focus: focus_id.as_ref() == Some(&choice.id),
                },
                t,
                window,
                move |page, _, cx| page.choose_background(&id, cx),
                cx,
            )
        };
        for choice in others {
            grid = grid.child(tile(self, choice, window, cx));
        }
        // P578: Choose image… opens Choose an image (P586).
        if view.choose_image {
            grid = grid.child(self.background_tile(
                Tile {
                    id: SharedString::from("scene-background-choose-image"),
                    label: SharedString::from(CHOOSE_IMAGE_LABEL),
                    selected: false,
                    disabled: false,
                    disabled_reason: None,
                    art: None,
                    focus: false,
                },
                t,
                window,
                |page, window, cx| {
                    page.controls.choose_image.open(window, cx);
                    cx.notify();
                },
                cx,
            ));
        }
        for choice in screens {
            grid = grid.child(tile(self, choice, window, cx));
        }

        let mut section = PanelSection::new("scene-camera-background")
            .title(view.label)
            .heading_level(3)
            .description_text(view.description)
            .children(view.cover_notice.map(|notice| {
                Alert::new("scene-background-cover-notice")
                    .variant(AlertVariant::Warning)
                    .title(notice.title)
                    .description(notice.description)
                    .action(
                        Button::new("scene-background-turn-off")
                            .label(notice.action_label)
                            .size(ButtonSize::Xs)
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choose_background(&ChoiceId::Off, cx);
                            })),
                    )
            }))
            .child(grid)
            .children(
                view.reason
                    .map(|reason| meta_line_id("scene-background-reason", reason, t)),
            );

        // P581: Blur strength, its marks under the track.
        if view.blur_pct.is_some() {
            section = section.child(self.knob_row(
                Knob::BlurStrength,
                BLUR_STRENGTH_LABEL,
                false,
                None,
                cx,
            ));
        }

        // P582–P584: a screen key's tuning and Hide edges.
        if let Some(screen) = &view.screen {
            let mut edges = div().flex().flex_wrap().gap(px(8.));
            for (index, (_, label)) in KEY_EDGES.into_iter().enumerate() {
                edges = edges.child(self.percent_field(
                    Field::Edge(index),
                    label,
                    copy::hide_edge_name(label),
                    true,
                    t,
                ));
            }
            section = section
                .child(self.knob_row(Knob::Similarity, copy::SIMILARITY, false, None, cx))
                .child(self.knob_row(Knob::Smoothness, copy::SMOOTHNESS, false, None, cx))
                .child(self.knob_row(Knob::Spill, copy::SPILL_REMOVAL, false, None, cx))
                .child(
                    div()
                        .id("scene-key-edges")
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(SectionLabel::new(copy::HIDE_EDGES))
                        .child(edges)
                        .child(meta_line(copy::HIDE_EDGES_HELP, t))
                        .children(key_edges_set(&screen.hide_edges).then(|| {
                            Button::new("scene-key-edges-reset")
                                .icon(IconName::ArrowCounterClockwise)
                                .label(copy::SHOW_ALL_EDGES)
                                .size(ButtonSize::Xs)
                                .variant(ButtonVariant::Outline)
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.set_hide_edges(key_edges_of(None))
                                }))
                        })),
                );
        }

        // P585: the hint.
        let section = section.children(
            view.hint
                .clone()
                .map(|hint| meta_line_id("scene-background-hint", hint, t)),
        );
        div()
            .relative()
            .child(section)
            .child(self.background_reveal_probe(inspector_scroll))
            .into_any_element()
    }

    /// P575: Background settings (⌘K, the Studio popover's Settings). The
    /// camera takes the stage's one selection and its Background comes into
    /// view with the pick focused (`layout-tab.tsx` 548-572). A scene with
    /// no camera hears nothing.
    pub fn reveal_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.studio.snapshot();
        let camera = snapshot.sources.scene.as_ref().and_then(|scene| {
            scene
                .sources
                .iter()
                .find(|source| source.kind == SceneSourceKind::Camera)
                .map(|source| source.id.clone())
        });
        let Some(camera) = camera else {
            return;
        };
        self.editor_state.selection = Some(InspectorSelection::Source(camera));
        self.update_editor(&snapshot, cx);
        self.background_reveal.set(true);
        self.background_focus_pending = true;
        window.focus(&self.background_focus, cx);
        cx.notify();
    }

    /// Scrolls the least that brings the painted section into view, once
    /// per request (`scrollIntoView({ block: 'nearest' })`).
    fn background_reveal_probe(&self, scroll: ScrollHandle) -> impl IntoElement {
        let reveal = self.background_reveal.clone();
        gpui::canvas(
            move |bounds, window, _| {
                if !reveal.replace(false) {
                    return;
                }
                let view = scroll.bounds();
                let offset = scroll.offset();
                let (top, bottom) = (f32::from(bounds.top()), f32::from(bounds.bottom()));
                let (view_top, view_bottom) = (f32::from(view.top()), f32::from(view.bottom()));
                let shift = if top < view_top || bottom - top > view_bottom - view_top {
                    view_top - top
                } else if bottom > view_bottom {
                    view_bottom - bottom
                } else {
                    return;
                };
                let max = f32::from(scroll.max_offset().y);
                let y = (f32::from(offset.y) + shift).clamp(-max, 0.);
                scroll.set_offset(point(offset.x, px(y)));
                window.refresh();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// `choose(id)`: the pick's background, applied at once.
    fn choose_background(&mut self, choice: &ChoiceId, cx: &mut Context<Self>) {
        let next = background_for_choice(&self.editor.camera_background, choice);
        let camera = self.editor.camera_id.clone();
        if let Some(next) = self
            .editor_state
            .background_draft
            .commit(camera.as_deref(), next)
        {
            self.apply_camera_background(next);
        }
        self.refresh_editor(cx);
    }

    /// P556: Reset camera settings? (`CameraResetButton`'s ConfirmDialog).
    /// P586: Choose an image: the camera's background pictures, Open Images
    /// and Done (`camera-background-section.tsx`'s dialog): the Images
    /// library's pictures, imports included (plan 264 C1); an empty one
    /// says how to add one.
    pub(super) fn choose_image_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.controls.choose_image.is_open() {
            return div().into_any_element();
        }
        let t = theme::resolve(None, window, cx);
        let selected = self
            .editor
            .background
            .as_ref()
            .and_then(|view| view.selected.clone());
        #[cfg(debug_assertions)]
        let empty_for_smoke = self
            .smoke_scene_banners_seed
            .as_ref()
            .and_then(|seed| seed.choose_image_empty)
            == Some(true);
        #[cfg(not(debug_assertions))]
        let empty_for_smoke = false;
        let images: Vec<Choice> = if empty_for_smoke {
            Vec::new()
        } else {
            let catalog = camera_images(&self.studio.background_registry());
            let room_open = talk_show_room(self.studio.cloud_now().status.as_ref()).open;
            choices(&ChoicesInput {
                images: &catalog,
                camera_selected: self.editor.camera_id.is_some(),
                effects_lock: effects_lock(
                    room_open,
                    crate::cameras::background_limit(self.editor.camera_id.as_deref()),
                ),
                platform: self.model.platform,
                image_limit: None,
            })
            .into_iter()
            .filter(|choice| matches!(choice.id, ChoiceId::Image(_)))
            .collect()
        };
        let body: AnyElement = if images.is_empty() {
            Empty::new()
                .description(CHOOSE_IMAGE_EMPTY)
                .into_any_element()
        } else {
            let page = cx.entity().downgrade();
            image_tiles(&images, selected.as_ref(), t, move |choice, window, cx| {
                let _ = page.update(cx, |page, cx| {
                    page.choose_background(&choice, cx);
                    page.controls.choose_image.close(window, cx);
                    cx.notify();
                });
            })
        };
        Dialog::new(
            "scene-choose-image",
            &self.controls.choose_image,
            CHOOSE_IMAGE_TITLE,
        )
        .size(DialogSize::Lg)
        .description(CHOOSE_IMAGE_DESCRIPTION)
        .child(body)
        .footer(
            Button::new("scene-choose-image-open-images")
                .label(OPEN_IMAGES_LABEL)
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.controls.choose_image.close(window, cx);
                    this.navigate(SceneNavigate::Page(PageId::Assets), cx);
                    cx.notify();
                })),
        )
        .footer(
            Button::new("scene-choose-image-done")
                .label(DONE_LABEL)
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.controls.choose_image.close(window, cx);
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    pub(super) fn camera_reset_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.controls.camera_reset.is_open() {
            return div().into_any_element();
        }
        Dialog::new(
            "scene-camera-reset-dialog",
            &self.controls.camera_reset,
            inspector_copy::CAMERA_RESET_TITLE,
        )
        .size(DialogSize::Sm)
        .alert()
        .description(inspector_copy::CAMERA_RESET_DESCRIPTION)
        .footer(
            Button::new("scene-camera-reset-cancel")
                .label(list_copy::CANCEL)
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.controls.camera_reset.close(window, cx);
                    cx.notify();
                })),
        )
        .footer(
            Button::new("scene-camera-reset-confirm")
                .label(inspector_copy::CAMERA_RESET_LABEL)
                .variant(ButtonVariant::Destructive)
                .on_click(cx.listener(|this, _, window, cx| {
                    let studio = this.studio.clone();
                    let camera = this.editor.other_camera.clone();
                    this.run(async move {
                        studio.reset_camera(camera.as_deref()).await;
                    });
                    this.controls.camera_reset.close(window, cx);
                    cx.notify();
                })),
        )
        .into_any_element()
    }
}
