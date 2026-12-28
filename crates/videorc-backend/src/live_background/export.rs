//! The generated desktop JSON (plan 190): Rust owns the catalogue, the uniform
//! packing and the size rules; the desktop reads them from two generated files
//! instead of re-deriving them.
//!
//! - `live-backgrounds.catalog.generated.json`: ids, names, looks and poster
//!   asset ids (the Assets page and main's poster registration).
//! - `live-backgrounds.render.generated.json`: rates, poster phases, packed
//!   per-look uniforms, the GLSL per pass (with each pass's kind and, for an
//!   instanced pass, its vertex shader and per-look instance counts) and
//!   size cases the JS runner must reproduce (the Electron previews and the
//!   S1 cost probe).
//!
//! Regenerate with
//! `VIDEORC_UPDATE_LIVE_BACKGROUND_JSON=1 cargo test -p videorc-backend live_background::export`.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::glsl::{PassBlend, PassKind, VERTEX, fragment_source, passes, vertex_source};
use super::guard::GuardLevel;
use super::looks::{
    ALL_LIVE_BACKGROUNDS, BASE_COLOR, UNIFORM_VEC4_COUNT, css_id, display_name,
    ferrofluid_look_camera, ghost_fibers_instances, looks, poster_asset_id,
};
use super::room::room_name;
use super::sizes::{
    BEAMS_FIELD_SCALE, BEAMS_MAX_FIELD_PIXELS, FERROFLUID_BOUND_CELL, FERROFLUID_CELL,
    PLASMA_MAX_LIGHT_PIXELS, SOFT_MAX_SHORT_SIDE, beams_field_size, dither_cell, dither_field_size,
    ferrofluid_grid, ghost_fibers_bloom_sizes, internal_size, max_short_side, min_half_short_side,
    pixel_valley_field_size, plasma_sizes, silk_field_size,
};
use super::steps::{StepSize, step_plan};
use crate::protocol::LiveBackgroundId;

fn desktop_shared(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/desktop/src/shared")
        .join(file)
}

fn catalog() -> Value {
    json!({
        "_generated": "By crates/videorc-backend/src/live_background/export.rs. Do not edit.",
        "backgrounds": ALL_LIVE_BACKGROUNDS.iter().map(|id| json!({
            "id": css_id(*id),
            "name": display_name(*id),
            "looks": looks(*id).iter().map(|look| json!({
                "id": look.id,
                "name": look.name,
                "posterAssetId": poster_asset_id(*id, look.id),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn size_cases() -> Value {
    let outputs = [
        (1920, 1080),
        (1080, 1920),
        (3840, 2160),
        (2560, 1440),
        (1280, 720),
    ];
    let mut cases = Vec::new();
    for id in [
        LiveBackgroundId::Silk,
        LiveBackgroundId::LineWaves,
        LiveBackgroundId::Dither,
        LiveBackgroundId::Ferrofluid,
        LiveBackgroundId::Veils,
        LiveBackgroundId::Smoke,
        LiveBackgroundId::Topography,
        LiveBackgroundId::DotField,
        LiveBackgroundId::PixelValley,
        LiveBackgroundId::RainyWindow,
        LiveBackgroundId::Canyon,
        LiveBackgroundId::Cloudbank,
        LiveBackgroundId::Frost,
    ] {
        for output in outputs {
            for (level, name) in [(GuardLevel::Full, "full"), (GuardLevel::Half, "half")] {
                let view = internal_size(id, output, level);
                cases.push(json!({
                    "id": css_id(id),
                    "output": [output.0, output.1],
                    "level": name,
                    "view": [view.0, view.1],
                }));
            }
        }
    }
    let views = [(1920, 1080), (1080, 1920), (960, 540), (1280, 720)];
    let plasma = views
        .iter()
        .map(|view| {
            let sizes = plasma_sizes(*view);
            json!({
                "view": [view.0, view.1],
                "coarse": [sizes.coarse.0, sizes.coarse.1],
                "fine": [sizes.fine.0, sizes.fine.1],
                "down": sizes.down.iter().map(|size| [size.0, size.1]).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let silk = views
        .iter()
        .map(|view| {
            let field = silk_field_size(*view);
            json!({ "view": [view.0, view.1], "field": [field.0, field.1] })
        })
        .collect::<Vec<_>>();
    // Plan 194: Beams' field (3840 × 2160 never reaches it, but 2560 × 1440
    // proves the cap), Dither's cells per look, Ferrofluid's grid per look
    // and aspect, Ghost Fibers' bloom chain.
    let beams = [(1920, 1080), (1080, 1920), (2560, 1440), (960, 540)]
        .iter()
        .map(|view| {
            let field = beams_field_size(*view);
            json!({ "view": [view.0, view.1], "field": [field.0, field.1] })
        })
        .collect::<Vec<_>>();
    let dither = [
        (1920, 1080),
        (1080, 1920),
        (3840, 2160),
        (2560, 1440),
        (1280, 720),
    ]
    .iter()
    .flat_map(|view| {
        looks(LiveBackgroundId::Dither).iter().map(|look| {
            let pixel_size = look.statics[1][2];
            let field = dither_field_size(*view, pixel_size);
            json!({
                "view": [view.0, view.1],
                "look": look.id,
                "cell": dither_cell(*view, pixel_size),
                "field": [field.0, field.1],
            })
        })
    })
    .collect::<Vec<_>>();
    let pixel_valley = [(1920, 1080), (1080, 1920), (1366, 768), (1440, 1080)]
        .iter()
        .map(|view| {
            let field = pixel_valley_field_size(*view);
            json!({ "view": [view.0, view.1], "field": [field.0, field.1] })
        })
        .collect::<Vec<_>>();
    let ferrofluid = views
        .iter()
        .flat_map(|view| {
            looks(LiveBackgroundId::Ferrofluid).iter().map(|look| {
                let grid = ferrofluid_grid(&ferrofluid_look_camera(look), *view);
                json!({
                    "view": [view.0, view.1],
                    "look": look.id,
                    "origin": [grid.origin.0, grid.origin.1],
                    "size": [grid.size.0, grid.size.1],
                    "bound": [grid.bound.0, grid.bound.1],
                })
            })
        })
        .collect::<Vec<_>>();
    let ghost_fibers = views
        .iter()
        .map(|view| {
            let bloom = ghost_fibers_bloom_sizes(*view);
            json!({
                "view": [view.0, view.1],
                "bloom": bloom.iter().map(|size| [size.0, size.1]).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "internal": cases,
        "plasma": plasma,
        "silkField": silk,
        "beamsField": beams,
        "dither": dither,
        "ferrofluid": ferrofluid,
        "pixelValleyField": pixel_valley,
        "ghostFibersBloom": ghost_fibers,
    })
}

fn pass_entry(pass: super::glsl::LivePass, look: &super::looks::LiveLook) -> Value {
    let mut entry = json!({
        "key": pass.key(),
        "clears": pass.clears_target(),
    });
    match pass.kind(look) {
        PassKind::FullScreen => {
            entry["kind"] = json!("full-screen");
        }
        PassKind::Instanced {
            vertices, blend, ..
        } => {
            entry["kind"] = json!("instanced");
            entry["vertices"] = json!(vertices);
            entry["blend"] = json!(match blend {
                PassBlend::Replace => "replace",
                PassBlend::Additive => "additive",
            });
            entry["vertexShader"] = Value::String(vertex_source(pass).into_owned());
        }
    }
    entry
}

/// A step's size as the JS runner reads it: `[w, h]`, `"view"` or `"quarter"`.
fn step_size(size: StepSize) -> Value {
    match size {
        StepSize::Fixed(width, height) => json!([width, height]),
        StepSize::View => json!("view"),
        StepSize::Quarter => json!("quarter"),
    }
}

/// The steps of a background that keeps pictures between frames, else null.
fn steps(id: LiveBackgroundId) -> Value {
    step_plan(id).map_or(Value::Null, |plan| {
        json!({
            "steps": plan.steps.iter().map(|step| json!({
                "pass": step.pass.key(),
                "size": step_size(step.size),
                "kept": step.kept,
                "reads": step.reads,
            })).collect::<Vec<_>>(),
            "last": plan.last.key(),
            "reads": plan.reads,
        })
    })
}

fn render() -> Value {
    json!({
        "_generated": "By crates/videorc-backend/src/live_background/export.rs. Do not edit.",
        "uniformVec4Count": UNIFORM_VEC4_COUNT,
        "baseColor": BASE_COLOR,
        "softMaxShortSide": SOFT_MAX_SHORT_SIDE,
        "plasmaMaxLightPixels": PLASMA_MAX_LIGHT_PIXELS,
        "beamsFieldScale": BEAMS_FIELD_SCALE,
        "beamsMaxFieldPixels": BEAMS_MAX_FIELD_PIXELS,
        "ferrofluidCell": FERROFLUID_CELL,
        "ferrofluidBoundCell": FERROFLUID_BOUND_CELL,
        "vertex": VERTEX,
        // A room is a still and films (`room.rs`): Electron shows its poster.
        "backgrounds": ALL_LIVE_BACKGROUNDS.iter().filter(|id| room_name(**id).is_none()).map(|id| json!({
            "id": css_id(*id),
            "maxShortSide": max_short_side(*id),
            "minHalfShortSide": min_half_short_side(*id),
            "plan": steps(*id),
            "shaders": passes(*id).iter().map(|pass| (
                pass.key().to_string(),
                Value::String(fragment_source(*pass).into_owned()),
            )).collect::<serde_json::Map<_, _>>(),
            // The passes in render order with their kind; an instanced
            // pass's vertex shader rides here (the first look stands in for
            // the kind, which never differs between looks).
            "passes": passes(*id).iter().map(|pass| pass_entry(*pass, &looks(*id)[0])).collect::<Vec<_>>(),
            "looks": looks(*id).iter().map(|look| {
                let mut entry = json!({
                    "id": look.id,
                    "rate": look.rate,
                    "period": look.period,
                    "posterPhase": look.poster_phase,
                    "statics": look.statics,
                });
                if *id == LiveBackgroundId::GhostFibers {
                    let instances = ghost_fibers_instances(look);
                    entry["instances"] = json!({ "dots": instances.dots, "dust": instances.dust });
                }
                entry
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "sizeCases": size_cases(),
        "uniformCases": uniform_cases(),
    })
}

/// Packed uniforms the JS runner must reproduce exactly.
fn uniform_cases() -> Value {
    let cases = [
        (
            LiveBackgroundId::Silk,
            "midnight",
            (480, 270),
            (1920, 1080),
            3.25,
            0.4,
        ),
        (
            LiveBackgroundId::LineWaves,
            "aurora",
            (3840, 2160),
            (3840, 2160),
            120.5,
            0.0,
        ),
        (
            LiveBackgroundId::PlasmaWave,
            "glacier",
            (640, 360),
            (1920, 1080),
            6.0,
            0.95,
        ),
        (
            LiveBackgroundId::GhostFibers,
            "fiber",
            (1920, 1080),
            (1920, 1080),
            9.0,
            0.0,
        ),
        (
            LiveBackgroundId::Ferrofluid,
            "ember",
            (139, 92),
            (1920, 1080),
            5.0,
            0.2,
        ),
        (
            LiveBackgroundId::ColorBends,
            "ocean",
            (1080, 1920),
            (1080, 1920),
            3.0,
            0.0,
        ),
        // Two and a half loops in: the shader gets the half.
        (
            LiveBackgroundId::Veils,
            "cold-veil",
            (1920, 1080),
            (1920, 1080),
            75.0,
            0.0,
        ),
    ];
    cases
        .iter()
        .map(|(id, look, target, view, phase, dim)| {
            let (resolved, _) = super::looks::look_or_first(*id, look);
            json!({
                "id": css_id(*id),
                "look": look,
                "target": [target.0, target.1],
                "view": [view.0, view.1],
                "phase": phase,
                "dim": dim,
                "packed": super::looks::uniforms(resolved, *target, *view, *phase, *dim as f32),
            })
        })
        .collect()
}

fn check_or_write(file: &str, value: Value) {
    let path = desktop_shared(file);
    let text = format!("{}\n", serde_json::to_string_pretty(&value).unwrap());
    if std::env::var("VIDEORC_UPDATE_LIVE_BACKGROUND_JSON").as_deref() == Ok("1") {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    if current == text {
        return;
    }
    // Bytes can drift: serde_json pretty-print, and Ghost Fibers' orientation
    // `sin`/`cos` differ by one f32 ULP across libm (macOS wrote
    // 0.9999998807907104; Linux writes 0.9999999403953552). Compare the
    // trees so a catalogue / shader / size miss still fails, while a one-ulp
    // libm residual does not. 1e-6 is well under any real packed change.
    let current_value: Value = serde_json::from_str(&current).unwrap_or(Value::Null);
    let mut failures = Vec::new();
    values_close(&current_value, &value, "", &mut failures);
    assert!(
        failures.is_empty(),
        "{} is stale ({}). Regenerate with VIDEORC_UPDATE_LIVE_BACKGROUND_JSON=1 cargo test -p videorc-backend live_background::export",
        path.display(),
        failures.join("; ")
    );
}

fn values_close(current: &Value, expected: &Value, path: &str, failures: &mut Vec<String>) {
    match (current, expected) {
        (Value::Null, Value::Null) | (Value::Bool(_), Value::Bool(_)) if current == expected => {}
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (
                a.as_f64().unwrap_or(f64::NAN),
                b.as_f64().unwrap_or(f64::NAN),
            );
            if (a - b).abs() > 1e-6 {
                failures.push(format!("{path}: {a} vs {b}"));
            }
        }
        (Value::String(a), Value::String(b)) if a == b => {}
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (left, right)) in a.iter().zip(b).enumerate() {
                values_close(left, right, &format!("{path}[{i}]"), failures);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                match (a.get(key), b.get(key)) {
                    (Some(left), Some(right)) => {
                        values_close(left, right, &format!("{path}.{key}"), failures);
                    }
                    (None, Some(_)) => failures.push(format!("{path}.{key}: missing in file")),
                    (Some(_), None) => failures.push(format!("{path}.{key}: extra in file")),
                    (None, None) => {}
                }
            }
        }
        _ => failures.push(format!(
            "{path}: {} vs {}",
            value_kind(current),
            value_kind(expected)
        )),
    }
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[test]
fn the_desktop_catalog_json_is_current() {
    check_or_write("live-backgrounds.catalog.generated.json", catalog());
}

#[test]
fn the_desktop_render_json_is_current() {
    check_or_write("live-backgrounds.render.generated.json", render());
}

#[test]
fn values_close_allows_a_libm_ulp_and_refuses_a_real_miss() {
    let mut failures = Vec::new();
    values_close(
        &json!(0.9999998807907104),
        &json!(0.9999999403953552),
        "",
        &mut failures,
    );
    assert!(failures.is_empty(), "{failures:?}");
    values_close(
        &json!({"a": "shader"}),
        &json!({"a": "other"}),
        "",
        &mut failures,
    );
    assert_eq!(failures, [".a: string vs string"]);
    failures.clear();
    values_close(
        &json!({"n": 810.0}),
        &json!({"n": 1080.0}),
        "",
        &mut failures,
    );
    assert_eq!(failures, [".n: 810 vs 1080"]);
}
