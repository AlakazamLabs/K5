//! Develop settings (`crs:`): which fields the pack understands, how they group into merge
//! units, and which an agent may write.
//!
//! The field names and ranges here were learned from sidecar files and from diffs between
//! saves; nothing is copied from anyone's code or tables. A raw developer's render of these
//! values is its own: the pack carries numbers, never a look.
//!
//! **Writes are narrow.** An agent writes only a [`Control`] (a named, understood field),
//! range-checked, on a packet whose process version is one of [`PROCESS_VERSIONS`], and never
//! on a packet that says its settings are already applied (`crs:AlreadyApplied="True"`). Every
//! other `crs:` field is carried byte-exact.

/// The process versions whose field names this table describes. A packet with another one is
/// read, never written by an agent.
pub const PROCESS_VERSIONS: &[&str] = &["6.7", "10.0", "11.0", "15.4"];

/// How a control's value is spelled in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Signed, two decimals: `+0.70`, `-1.25`, `0.00`.
    Signed2,
    /// A signed whole number: `+12`, `-5`, `0`.
    SignedInt,
    /// A whole number: `5200`.
    Int,
    /// A fraction, six decimals: `0.125000`.
    Fraction6,
}

/// One control an agent may set: our name, the field, its range and spelling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Control {
    /// The verb's name for it (`exposure`).
    pub name: &'static str,
    /// The `crs:` local name (`Exposure2012`).
    pub field: &'static str,
    pub min: f64,
    pub max: f64,
    pub format: Format,
}

const fn c(name: &'static str, field: &'static str, min: f64, max: f64, format: Format) -> Control {
    Control {
        name,
        field,
        min,
        max,
        format,
    }
}

use Format::{Fraction6, Int, Signed2, SignedInt};

/// The controls an agent may set (`develop set`, `crop set`).
pub const CONTROLS: &[Control] = &[
    c("exposure", "Exposure2012", -5.0, 5.0, Signed2),
    c("contrast", "Contrast2012", -100.0, 100.0, SignedInt),
    c("highlights", "Highlights2012", -100.0, 100.0, SignedInt),
    c("shadows", "Shadows2012", -100.0, 100.0, SignedInt),
    c("whites", "Whites2012", -100.0, 100.0, SignedInt),
    c("blacks", "Blacks2012", -100.0, 100.0, SignedInt),
    c("texture", "Texture", -100.0, 100.0, SignedInt),
    c("clarity", "Clarity2012", -100.0, 100.0, SignedInt),
    c("dehaze", "Dehaze", -100.0, 100.0, SignedInt),
    c("vibrance", "Vibrance", -100.0, 100.0, SignedInt),
    c("saturation", "Saturation", -100.0, 100.0, SignedInt),
    c("temperature", "Temperature", 2000.0, 50000.0, Int),
    c("tint", "Tint", -150.0, 150.0, SignedInt),
    c("crop_top", "CropTop", 0.0, 1.0, Fraction6),
    c("crop_left", "CropLeft", 0.0, 1.0, Fraction6),
    c("crop_bottom", "CropBottom", 0.0, 1.0, Fraction6),
    c("crop_right", "CropRight", 0.0, 1.0, Fraction6),
    c("crop_angle", "CropAngle", -45.0, 45.0, Signed2),
];

/// Coupled fields: each group is one merge unit, so a concurrent change to any two of its
/// fields is one conflict, never a half-and-half mix.
pub const GROUPS: &[(&str, &[&str])] = &[
    (
        "white_balance",
        &[
            "WhiteBalance",
            "Temperature",
            "Tint",
            "IncrementalTemperature",
            "IncrementalTint",
        ],
    ),
    (
        "crop",
        &[
            "HasCrop",
            "CropTop",
            "CropLeft",
            "CropBottom",
            "CropRight",
            "CropAngle",
            "CropConstrainToWarp",
        ],
    ),
    (
        "tone_curve",
        &[
            "ToneCurveName2012",
            "ToneCurvePV2012",
            "ToneCurvePV2012Red",
            "ToneCurvePV2012Green",
            "ToneCurvePV2012Blue",
        ],
    ),
    ("profile", &["CameraProfile", "CameraProfileDigest", "Look"]),
    ("process", &["ProcessVersion"]),
];

/// The control named `name`.
pub fn control(name: &str) -> Option<&'static Control> {
    CONTROLS.iter().find(|c| c.name == name)
}

/// The control writing `field`.
pub fn control_of_field(field: &str) -> Option<&'static Control> {
    CONTROLS.iter().find(|c| c.field == field)
}

/// The coupled group `field` belongs to.
pub fn group_of(field: &str) -> Option<&'static str> {
    GROUPS
        .iter()
        .find(|(_, fs)| fs.contains(&field))
        .map(|(g, _)| *g)
}

/// Whether the pack merges `field` as a unit of its own (a control or a group member); every
/// other `crs:` field is carried, the app's latest save winning.
pub fn understood(field: &str) -> bool {
    control_of_field(field).is_some() || group_of(field).is_some()
}

/// A value as the file spells it, or `None` when it is out of the control's range or not a
/// finite number.
pub fn spell(c: &Control, v: f64) -> Option<String> {
    if !v.is_finite() || v < c.min || v > c.max {
        return None;
    }
    Some(match c.format {
        Format::Signed2 => {
            let r = (v * 100.0).round() / 100.0;
            if r == 0.0 {
                "0.00".to_owned()
            } else {
                format!("{r:+.2}")
            }
        }
        Format::SignedInt => {
            let r = v.round() as i64;
            if r == 0 {
                "0".to_owned()
            } else {
                format!("{r:+}")
            }
        }
        Format::Int => format!("{}", v.round() as i64),
        Format::Fraction6 => format!("{v:.6}"),
    })
}

/// A field's number as the file spells it (`+0.70`, `-5`, `5200`).
pub fn number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}
