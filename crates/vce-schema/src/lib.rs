//! Versioned edit-plan schema types and validation for the Video Composer Engine.
//!
//! The JSON Schema shipped in `schemas/edit_plan.schema.json` is embedded here so
//! callers can export it without needing a checkout of the repository.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Current edit-plan schema version. Bump this when the wire format changes.
pub const SCHEMA_VERSION: &str = "0.1.0";

/// The canonical draft 2020-12 JSON Schema for [`Plan`].
pub const EDIT_PLAN_SCHEMA: &str = include_str!("../../../schemas/edit_plan.schema.json");

/// Return the embedded JSON Schema as a string slice.
pub fn edit_plan_schema() -> &'static str {
    EDIT_PLAN_SCHEMA
}

/// Write the embedded JSON Schema to `path`.
pub fn write_edit_plan_schema(path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
    std::fs::write(path, EDIT_PLAN_SCHEMA)
}

/// Root edit plan. An AI or editor writes this object as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema_version: String,
    pub output: Output,
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// Flat layer list. Prefer this over nested tracks; ordering is driven by `z_order`.
    #[serde(default)]
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vei: Option<Vei>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_format: Option<PixelFormat>,
    /// Background as `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

impl Output {
    pub fn pixel_format(&self) -> PixelFormat {
        self.pixel_format.unwrap_or(PixelFormat::Yuv420p)
    }

    pub fn background(&self) -> &str {
        self.background.as_deref().unwrap_or("#000000")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PixelFormat {
    Rgba8,
    Yuv420p,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub id: String,
    pub path: String,
    pub kind: AssetKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Video,
    Image,
    Audio,
    Lut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub id: String,
    #[serde(rename = "type")]
    pub layer_type: LayerType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Inclusive start time in seconds.
    #[serde(rename = "in")]
    pub in_sec: f64,
    /// Exclusive end time in seconds.
    pub out: f64,
    /// Higher values render on top.
    pub z_order: i32,
    /// Optional transform parent. Parent transforms multiply into children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default)]
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframes: Option<HashMap<String, Vec<Keyframe>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<Effect>>,

    // Type-specific fields. Only the fields relevant to `layer_type` are used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_in: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_out: Option<f64>,
    /// Playback speed multiplier for time remap. `source_time = source_in + (t - in) * speed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// Playback volume multiplier for audio layers (0..=1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ShapeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f64>,
    /// Extra horizontal gap between glyphs, in pixels. Negative values tighten text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    /// Line advance multiplier for `\n`-separated text. Defaults to 1.2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    /// Optional caption/callout box drawn behind text glyphs, as `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Padding between the text background box and the glyphs, in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_padding: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayerType {
    Video,
    Audio,
    Image,
    Text,
    Shape,
    Solid,
    Adjustment,
    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
    SoftLight,
}

impl Default for BlendMode {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeKind {
    Rect,
    Ellipse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transform {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default = "default_scale")]
    pub scale_x: f64,
    #[serde(default = "default_scale")]
    pub scale_y: f64,
    #[serde(default)]
    pub rotation_deg: f64,
    /// Normalized anchor, 0.5 is the center of the layer.
    #[serde(default = "default_anchor")]
    pub anchor_x: f64,
    #[serde(default = "default_anchor")]
    pub anchor_y: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation_deg: 0.0,
            anchor_x: 0.5,
            anchor_y: 0.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    /// Time in seconds, relative to the layer's `in`.
    pub t: f64,
    pub v: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub easing: Option<Easing>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    #[serde(rename = "type")]
    pub mask_type: MaskType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feather: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaskType {
    Rect,
    Ellipse,
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    #[serde(rename = "type")]
    pub effect_type: EffectType,
    #[serde(default)]
    pub params: Map<String, Value>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectType {
    ColorGrade,
    Curves,
    Lut,
    GaussianBlur,
    Glow,
    Vignette,
    ChromaticAberration,
}

impl EffectType {
    /// Required keys inside `params` for this effect type.
    pub fn required_params(self) -> &'static [&'static str] {
        match self {
            Self::ColorGrade => &["exposure", "contrast", "saturation"],
            Self::Curves => &["points"],
            Self::Lut => &["asset_id"],
            Self::GaussianBlur => &["sigma"],
            Self::Glow => &["intensity", "radius"],
            Self::Vignette => &["amount"],
            Self::ChromaticAberration => &["amount"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vei {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement_refs: Option<Vec<MeasurementRef>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasurementRef {
    pub measurement_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<f64>,
}

fn default_opacity() -> f64 {
    1.0
}

fn default_scale() -> f64 {
    1.0
}

fn default_anchor() -> f64 {
    0.5
}

fn default_true() -> bool {
    true
}

/// A single validation failure with a JSON-pointer-like path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    pub path: String,
    pub code: String,
    pub message: String,
}

impl ValidationError {
    pub fn new(path: impl Into<String>, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]: {}", self.path, self.code, self.message)
    }
}

impl std::error::Error for ValidationError {}

/// Validate a parsed [`Plan`]. Returns every problem found, not just the first.
pub fn validate_plan(plan: &Plan) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();

    if plan.schema_version != SCHEMA_VERSION {
        errors.push(ValidationError::new(
            "$.schema_version",
            "unsupported_version",
            format!(
                "expected schema_version {SCHEMA_VERSION}, got {}",
                plan.schema_version
            ),
        ));
    }

    validate_output(&plan.output, &mut errors);

    let mut asset_ids = HashSet::new();
    let mut asset_kinds = HashMap::new();
    for (i, asset) in plan.assets.iter().enumerate() {
        let path = format!("$.assets[{i}]");
        if asset.id.trim().is_empty() {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                "empty_asset_id",
                "asset id must not be empty",
            ));
        } else if !asset_ids.insert(asset.id.clone()) {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                "duplicate_asset_id",
                format!("duplicate asset id {}", asset.id),
            ));
        }
        if asset.path.trim().is_empty() {
            errors.push(ValidationError::new(
                format!("{path}.path"),
                "empty_asset_path",
                "asset path must not be empty",
            ));
        }
        asset_kinds.insert(asset.id.clone(), asset.kind);
    }

    let mut layer_ids = HashSet::new();
    let mut parent_of: HashMap<String, Option<String>> = HashMap::new();
    for (i, layer) in plan.layers.iter().enumerate() {
        let path = format!("$.layers[{i}]");
        if layer.id.trim().is_empty() {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                "empty_layer_id",
                "layer id must not be empty",
            ));
        } else if !layer_ids.insert(layer.id.clone()) {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                "duplicate_layer_id",
                format!("duplicate layer id {}", layer.id),
            ));
        }
        parent_of.insert(layer.id.clone(), layer.parent_id.clone());

        validate_layer(layer, &path, &asset_kinds, &mut errors);
    }

    validate_parents(plan, &parent_of, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_output(output: &Output, errors: &mut Vec<ValidationError>) {
    if output.width == 0 {
        errors.push(ValidationError::new(
            "$.output.width",
            "invalid_dimension",
            "width must be greater than zero",
        ));
    }
    if output.height == 0 {
        errors.push(ValidationError::new(
            "$.output.height",
            "invalid_dimension",
            "height must be greater than zero",
        ));
    }
    if !output.fps.is_finite() || output.fps <= 0.0 {
        errors.push(ValidationError::new(
            "$.output.fps",
            "invalid_fps",
            "fps must be a finite number greater than zero",
        ));
    }
    if let Some(duration) = output.duration_seconds {
        if !duration.is_finite() || duration <= 0.0 {
            errors.push(ValidationError::new(
                "$.output.duration_seconds",
                "invalid_duration",
                "duration_seconds must be a finite number greater than zero",
            ));
        }
    }
    if let Some(background) = &output.background {
        if parse_hex_color(background).is_none() {
            errors.push(ValidationError::new(
                "$.output.background",
                "invalid_color",
                "background must be a #RRGGBB color",
            ));
        }
    }
}

fn validate_layer(
    layer: &Layer,
    path: &str,
    asset_kinds: &HashMap<String, AssetKind>,
    errors: &mut Vec<ValidationError>,
) {
    if !layer.in_sec.is_finite() || layer.in_sec < 0.0 {
        errors.push(ValidationError::new(
            format!("{path}.in"),
            "invalid_time",
            "in must be a finite, non-negative number",
        ));
    }
    if !layer.out.is_finite() || layer.out <= layer.in_sec {
        errors.push(ValidationError::new(
            format!("{path}.out"),
            "invalid_time_range",
            "out must be finite and greater than in",
        ));
    }
    if !layer.opacity.is_finite() || !(0.0..=1.0).contains(&layer.opacity) {
        errors.push(ValidationError::new(
            format!("{path}.opacity"),
            "invalid_opacity",
            "opacity must be within 0..=1",
        ));
    }
    validate_transform(&layer.transform, &format!("{path}.transform"), errors);

    if let Some(parent) = &layer.parent_id {
        if parent.trim().is_empty() {
            errors.push(ValidationError::new(
                format!("{path}.parent_id"),
                "empty_parent_id",
                "parent_id must not be empty",
            ));
        } else if parent == &layer.id {
            errors.push(ValidationError::new(
                format!("{path}.parent_id"),
                "parent_cycle",
                format!("layer {} cannot parent itself", layer.id),
            ));
        }
    }

    match layer.layer_type {
        LayerType::Video => {
            require_asset(layer, path, AssetKind::Video, asset_kinds, errors);
            if let (Some(source_in), Some(source_out)) = (layer.source_in, layer.source_out) {
                if source_out <= source_in {
                    errors.push(ValidationError::new(
                        format!("{path}.source_out"),
                        "invalid_source_range",
                        "source_out must be greater than source_in",
                    ));
                }
            }
            if let Some(speed) = layer.speed {
                if !speed.is_finite() || speed <= 0.0 {
                    errors.push(ValidationError::new(
                        format!("{path}.speed"),
                        "invalid_speed",
                        "speed must be a finite number greater than zero",
                    ));
                }
            }
        }
        LayerType::Audio => {
            match layer.asset_id.as_deref() {
                None | Some("") => errors.push(ValidationError::new(
                    format!("{path}.asset_id"),
                    "missing_asset",
                    "audio layers require an asset_id",
                )),
                Some(asset_id) => match asset_kinds.get(asset_id) {
                    None => errors.push(ValidationError::new(
                        format!("{path}.asset_id"),
                        "missing_asset",
                        format!("unknown asset {asset_id}"),
                    )),
                    Some(AssetKind::Video) | Some(AssetKind::Audio) => {}
                    Some(_) => errors.push(ValidationError::new(
                        format!("{path}.asset_id"),
                        "asset_kind_mismatch",
                        format!("asset {asset_id} is not an audio source"),
                    )),
                },
            }
            if let Some(source_in) = layer.source_in {
                if !source_in.is_finite() || source_in < 0.0 {
                    errors.push(ValidationError::new(
                        format!("{path}.source_in"),
                        "invalid_source_in",
                        "source_in must be a finite, non-negative number",
                    ));
                }
            }
            if let Some(volume) = layer.volume {
                if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
                    errors.push(ValidationError::new(
                        format!("{path}.volume"),
                        "invalid_volume",
                        "volume must be within 0..=1",
                    ));
                }
            }
        }
        LayerType::Image => {
            require_asset(layer, path, AssetKind::Image, asset_kinds, errors);
        }
        LayerType::Text => {
            if layer.content.as_deref().unwrap_or("").is_empty() {
                errors.push(ValidationError::new(
                    format!("{path}.content"),
                    "missing_text_content",
                    "text layers require non-empty content",
                ));
            }
            if layer.font_size.map(|v| !v.is_finite() || v <= 0.0).unwrap_or(true) {
                errors.push(ValidationError::new(
                    format!("{path}.font_size"),
                    "missing_font_size",
                    "text layers require a positive font_size",
                ));
            }
            require_color(layer.color.as_deref(), &format!("{path}.color"), "text", errors);
            if let Some(spacing) = layer.letter_spacing {
                if !spacing.is_finite() {
                    errors.push(ValidationError::new(
                        format!("{path}.letter_spacing"),
                        "invalid_text_metric",
                        "letter_spacing must be finite",
                    ));
                }
            }
            if let Some(line_height) = layer.line_height {
                if !line_height.is_finite() || line_height <= 0.0 {
                    errors.push(ValidationError::new(
                        format!("{path}.line_height"),
                        "invalid_text_metric",
                        "line_height must be a finite number greater than zero",
                    ));
                }
            }
            if let Some(padding) = layer.background_padding {
                if !padding.is_finite() || padding < 0.0 {
                    errors.push(ValidationError::new(
                        format!("{path}.background_padding"),
                        "invalid_background_padding",
                        "background_padding must be a finite, non-negative number",
                    ));
                }
            }
            if let Some(background) = &layer.background {
                if parse_hex_color(background).is_none() {
                    errors.push(ValidationError::new(
                        format!("{path}.background"),
                        "invalid_color",
                        "text background must be #RRGGBB",
                    ));
                }
            }
        }
        LayerType::Shape => {
            if layer.shape.is_none() {
                errors.push(ValidationError::new(
                    format!("{path}.shape"),
                    "missing_shape",
                    "shape layers require a shape (rect or ellipse)",
                ));
            }
            if layer.width.map(|v| !v.is_finite() || v <= 0.0).unwrap_or(true) {
                errors.push(ValidationError::new(
                    format!("{path}.width"),
                    "missing_shape_size",
                    "shape layers require a positive width",
                ));
            }
            if layer.height.map(|v| !v.is_finite() || v <= 0.0).unwrap_or(true) {
                errors.push(ValidationError::new(
                    format!("{path}.height"),
                    "missing_shape_size",
                    "shape layers require a positive height",
                ));
            }
            require_color(layer.fill.as_deref(), &format!("{path}.fill"), "shape", errors);
        }
        LayerType::Solid => {
            require_color(layer.color.as_deref(), &format!("{path}.color"), "solid", errors);
        }
        LayerType::Adjustment | LayerType::Null => {}
    }

    if let Some(effects) = &layer.effects {
        for (i, effect) in effects.iter().enumerate() {
            let effect_path = format!("{path}.effects[{i}]");
            for required in effect.effect_type.required_params() {
                if !effect.params.contains_key(*required) {
                    errors.push(ValidationError::new(
                        format!("{effect_path}.params.{required}"),
                        "missing_effect_param",
                        format!(
                            "{:?} effects require param `{required}`",
                            effect.effect_type
                        ),
                    ));
                }
            }
            if effect.effect_type == EffectType::Lut {
                if let Some(Value::String(asset_id)) = effect.params.get("asset_id") {
                    match asset_kinds.get(asset_id) {
                        Some(AssetKind::Lut) => {}
                        Some(_) => errors.push(ValidationError::new(
                            format!("{effect_path}.params.asset_id"),
                            "asset_kind_mismatch",
                            format!("asset {asset_id} is not a lut"),
                        )),
                        None => errors.push(ValidationError::new(
                            format!("{effect_path}.params.asset_id"),
                            "missing_asset",
                            format!("unknown lut asset {asset_id}"),
                        )),
                    }
                }
            }
        }
    }

    if let Some(keyframes) = &layer.keyframes {
        for (property, frames) in keyframes {
            if property.trim().is_empty() {
                errors.push(ValidationError::new(
                    format!("{path}.keyframes"),
                    "empty_property_path",
                    "keyframe property paths must not be empty",
                ));
            }
            for (i, frame) in frames.iter().enumerate() {
                if !frame.t.is_finite() || frame.t < 0.0 {
                    errors.push(ValidationError::new(
                        format!("{path}.keyframes.{property}[{i}].t"),
                        "invalid_keyframe_time",
                        "keyframe time must be finite and non-negative",
                    ));
                }
            }
        }
    }
}

fn validate_transform(transform: &Transform, path: &str, errors: &mut Vec<ValidationError>) {
    let values = [
        ("x", transform.x),
        ("y", transform.y),
        ("scale_x", transform.scale_x),
        ("scale_y", transform.scale_y),
        ("rotation_deg", transform.rotation_deg),
        ("anchor_x", transform.anchor_x),
        ("anchor_y", transform.anchor_y),
    ];
    for (name, value) in values {
        if !value.is_finite() {
            errors.push(ValidationError::new(
                format!("{path}.{name}"),
                "invalid_transform",
                format!("transform.{name} must be finite"),
            ));
        }
    }
    if transform.scale_x == 0.0 || transform.scale_y == 0.0 {
        errors.push(ValidationError::new(
            path,
            "invalid_transform",
            "transform scale must not be zero",
        ));
    }
}

fn require_asset(
    layer: &Layer,
    path: &str,
    expected: AssetKind,
    asset_kinds: &HashMap<String, AssetKind>,
    errors: &mut Vec<ValidationError>,
) {
    match layer.asset_id.as_deref() {
        None | Some("") => errors.push(ValidationError::new(
            format!("{path}.asset_id"),
            "missing_asset",
            "layer requires an asset_id",
        )),
        Some(asset_id) => match asset_kinds.get(asset_id) {
            None => errors.push(ValidationError::new(
                format!("{path}.asset_id"),
                "missing_asset",
                format!("unknown asset {asset_id}"),
            )),
            Some(kind) if *kind != expected => errors.push(ValidationError::new(
                format!("{path}.asset_id"),
                "asset_kind_mismatch",
                format!("asset {asset_id} is not a {expected:?}"),
            )),
            Some(_) => {}
        },
    }
}

fn require_color(
    value: Option<&str>,
    path: &str,
    layer_kind: &str,
    errors: &mut Vec<ValidationError>,
) {
    match value {
        None => errors.push(ValidationError::new(
            path,
            "missing_color",
            format!("{layer_kind} layers require a #RRGGBB color"),
        )),
        Some(color) if parse_hex_color(color).is_none() => errors.push(ValidationError::new(
            path,
            "invalid_color",
            format!("{layer_kind} color must be #RRGGBB"),
        )),
        Some(_) => {}
    }
}

fn validate_parents(
    plan: &Plan,
    parent_of: &HashMap<String, Option<String>>,
    errors: &mut Vec<ValidationError>,
) {
    for layer in &plan.layers {
        if let Some(parent) = &layer.parent_id {
            if parent == &layer.id {
                continue;
            }
            if !parent_of.contains_key(parent) {
                errors.push(ValidationError::new(
                    format!("$.layers[{}].parent_id", layer.id),
                    "missing_parent",
                    format!("parent layer {parent} does not exist"),
                ));
                continue;
            }

            let mut seen = HashSet::new();
            let mut current = Some(layer.id.clone());
            while let Some(id) = current {
                if !seen.insert(id.clone()) {
                    errors.push(ValidationError::new(
                        format!("$.layers[{}].parent_id", layer.id),
                        "parent_cycle",
                        format!("parent chain for layer {} contains a cycle", layer.id),
                    ));
                    break;
                }
                current = parent_of.get(&id).cloned().flatten();
            }
        }
    }
}

/// Parse `#RRGGBB` into an `0xRRGGBB` integer.
pub fn parse_hex_color(color: &str) -> Option<u32> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Compute the effective duration, falling back to the furthest layer end.
pub fn effective_duration(plan: &Plan) -> f64 {
    plan.output.duration_seconds.unwrap_or_else(|| {
        plan.layers
            .iter()
            .map(|layer| layer.out)
            .fold(0.0_f64, f64::max)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const GOOD_PLAN: &str = r##"{
      "schema_version": "0.1.0",
      "output": {
        "width": 1920,
        "height": 1080,
        "fps": 30,
        "duration_seconds": 2.0,
        "pixel_format": "yuv420p",
        "background": "#101820"
      },
      "assets": [
        { "id": "clip", "path": "media/clip.mp4", "kind": "video" },
        { "id": "logo", "path": "media/logo.png", "kind": "image" }
      ],
      "layers": [
        {
          "id": "bg",
          "type": "solid",
          "in": 0.0,
          "out": 2.0,
          "z_order": 0,
          "color": "#101820"
        },
        {
          "id": "clip-layer",
          "type": "video",
          "in": 0.0,
          "out": 2.0,
          "z_order": 1,
          "asset_id": "clip",
          "opacity": 0.9,
          "blend_mode": "normal",
          "transform": { "x": 0, "y": 0, "scale_x": 1, "scale_y": 1 }
        },
        {
          "id": "logo-parent",
          "type": "null",
          "in": 0.0,
          "out": 2.0,
          "z_order": 2
        },
        {
          "id": "logo",
          "type": "image",
          "in": 0.5,
          "out": 1.5,
          "z_order": 3,
          "asset_id": "logo",
          "parent_id": "logo-parent",
          "keyframes": {
            "transform.x": [
              { "t": 0.0, "v": -200, "easing": "ease_out" },
              { "t": 1.0, "v": 200, "easing": "ease_in_out" }
            ]
          }
        }
      ]
    }"##;

    fn good_plan() -> Plan {
        serde_json::from_str(GOOD_PLAN).expect("good plan parses")
    }

    #[test]
    fn valid_plan_passes() {
        assert_eq!(validate_plan(&good_plan()), Ok(()));
    }

    #[test]
    fn embedded_schema_is_draft_2020_12() {
        let schema: Value = serde_json::from_str(edit_plan_schema()).expect("schema is JSON");
        assert_eq!(
            schema["$schema"],
            Value::String("https://json-schema.org/draft/2020-12/schema".to_string())
        );
        assert_eq!(schema["properties"]["schema_version"]["const"], "0.1.0");
    }

    fn text_layer(id: &str) -> Layer {
        let mut layer = good_plan().layers[0].clone();
        layer.id = id.to_string();
        layer.layer_type = LayerType::Text;
        layer.content = Some("HELLO\nWORLD".to_string());
        layer.font_size = Some(48.0);
        layer.color = Some("#FFFFFF".to_string());
        layer.background = Some("#101820".to_string());
        layer.background_padding = Some(12.0);
        layer.letter_spacing = Some(1.5);
        layer.line_height = Some(1.3);
        layer
    }

    #[test]
    fn text_motion_graphics_fields_validate() {
        let mut plan = good_plan();
        plan.layers.push(text_layer("caption"));
        assert_eq!(validate_plan(&plan), Ok(()));
    }

    #[test]
    fn text_background_padding_must_be_non_negative() {
        let mut plan = good_plan();
        let mut caption = text_layer("caption");
        caption.background_padding = Some(-1.0);
        plan.layers.push(caption);
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors
            .iter()
            .any(|e| e.code == "invalid_background_padding"));
    }

    #[test]
    fn text_line_height_must_be_positive() {
        let mut plan = good_plan();
        let mut caption = text_layer("caption");
        caption.line_height = Some(0.0);
        plan.layers.push(caption);
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "invalid_text_metric"));
    }

    #[test]
    fn text_background_must_be_hex() {
        let mut plan = good_plan();
        let mut caption = text_layer("caption");
        caption.background = Some("black".to_string());
        plan.layers.push(caption);
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "invalid_color"));
    }

    #[test]
    fn shape_size_keyframes_validate() {
        let mut plan = good_plan();
        let mut bar = good_plan().layers[0].clone();
        bar.id = "bar".to_string();
        bar.layer_type = LayerType::Shape;
        bar.shape = Some(ShapeKind::Rect);
        bar.width = Some(10.0);
        bar.height = Some(20.0);
        bar.fill = Some("#00FF00".to_string());
        let mut frames = HashMap::new();
        frames.insert(
            "width".to_string(),
            vec![
                Keyframe {
                    t: 0.0,
                    v: json!(10.0),
                    easing: Some(Easing::Linear),
                },
                Keyframe {
                    t: 1.0,
                    v: json!(200.0),
                    easing: None,
                },
            ],
        );
        bar.keyframes = Some(frames);
        plan.layers.push(bar);
        assert_eq!(validate_plan(&plan), Ok(()));
    }

    #[test]
    fn missing_asset_is_reported() {
        let mut plan = good_plan();
        plan.layers[1].asset_id = Some("does-not-exist".to_string());
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "missing_asset"));
    }

    #[test]
    fn parent_cycle_is_reported() {
        let mut plan = good_plan();
        plan.layers[2].parent_id = Some("logo".to_string());
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "parent_cycle"));
    }

    #[test]
    fn duplicate_layer_id_is_reported() {
        let mut plan = good_plan();
        plan.layers[1].id = "bg".to_string();
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "duplicate_layer_id"));
    }

    #[test]
    fn invalid_time_range_is_reported() {
        let mut plan = good_plan();
        let start = plan.layers[0].in_sec;
        plan.layers[0].out = start;
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "invalid_time_range"));
    }

    #[test]
    fn speed_out_of_range_is_reported() {
        let mut plan = good_plan();
        plan.layers[1].speed = Some(0.0);
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "invalid_speed"));
    }

    #[test]
    fn chromatic_aberration_requires_amount() {
        let mut plan = good_plan();
        plan.layers[0].effects = Some(vec![Effect {
            effect_type: EffectType::ChromaticAberration,
            params: Map::new(),
            enabled: true,
        }]);
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "missing_effect_param"));
    }

    #[test]
    fn opacity_out_of_range_is_reported() {
        let mut plan = good_plan();
        plan.layers[0].opacity = 1.5;
        let errors = validate_plan(&plan).expect_err("plan should fail");
        assert!(errors.iter().any(|e| e.code == "invalid_opacity"));
    }

    #[test]
    fn hex_colors_parse() {
        assert_eq!(parse_hex_color("#101820"), Some(0x101820));
        assert_eq!(parse_hex_color("101820"), None);
        assert_eq!(parse_hex_color("#XYZXYZ"), None);
    }
}
