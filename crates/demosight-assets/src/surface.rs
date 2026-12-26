//! What CS2's own surface shaders make of a material, beyond a texture and a tint: colour
//! correction behind a mask, packed normals, and one or two layers painted over the first.
//!
//! The corrected textures are made once when a map is read, so that drawing them costs nothing
//! more. Channels and defaults are those the shaders' own files name.

use crate::resource::{MaterialAlpha, MaterialTexture};
use heatel::material::half_octahedron_normal;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const ENVIRONMENT: &str = "csgo_environment.vfx";
const ENVIRONMENT_BLEND: &str = "csgo_environment_blend.vfx";
const LIGHTMAPPED: &str = "csgo_lightmappedgeneric.vfx";
const OVERLAY: &str = "csgo_static_overlay.vfx";
/// Where the textures are that stand for a parameter nobody set.
const DEFAULTS: &str = "materials/default/";
const FOLIAGE: &str = "csgo_foliage.vfx";
const WATER: &str = "csgo_water_fancy.vfx";
pub(crate) const GLASS: &str = "csgo_glass.vfx";
const PANES: &str = "csgo_simple_3layer_parallax.vfx";

/// How clean window glass is drawn: a thin blue-grey film, linear, and how much it covers.
pub(crate) const GLASS_COLOR: [f32; 4] = [0.55, 0.65, 0.7, 0.15];

/// What is painted over the first layer of a material. `SceneMesh::blend` and
/// `SceneMesh::over` say how much of it shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layers {
    /// How much of `SceneMesh::tints` the first layer takes.
    pub tinted: f32,
    pub level: Level,
    pub blending: Blending,
    pub second: Layer,
    /// Over the first two.
    pub third: Option<Layer>,
}

/// The coordinates of a vertex that a texture goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Placed {
    #[default]
    First,
    Second,
    /// Where it is in the world, seen along the axis that it faces most.
    World,
}

/// How paint and the heights of the layers decide which of them shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blending {
    /// The highest shows, and those less than the softness below it have a share. Heights with a
    /// scale below 0 turn the paint round: none of it shows the upper layer.
    #[default]
    Bands,
    /// Each layer is weighed against what shows below it. No paint shows none of it, all of it
    /// nothing else.
    Heights,
    /// The same with a smooth edge, for layers that share one texture of thresholds, which their
    /// heights add up to.
    Threshold,
}

/// How high a layer stands: by the alpha of its texture, less `zero`, times `scale`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub scale: f32,
    pub zero: f32,
}

/// A layer over the first one of a material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub texture: String,
    /// Scale and offset from the texture coordinates of the first layer, or from those of
    /// `SceneMesh::over` if it is `apart`.
    pub uv: [f32; 4],
    pub apart: bool,
    /// How much of `SceneMesh::tints` it takes.
    pub tinted: f32,
    pub level: Level,
    /// Half the height of the edge between it and what is below.
    pub softness: f32,
    /// How much the height of what is below counts, for `Blending::Heights`.
    pub weight_below: f32,
    /// How much it thins out where its own texture is low.
    pub thinned: f32,
    /// How much it shades or lights what is below, as twice its colour does.
    pub overlay: f32,
    /// How much it covers what is below.
    pub covers: f32,
    pub facing: Option<Facing>,
    pub seam: Option<Seam>,
}

/// What the edge between a layer and what is below looks like, such as the dirt along the rim of
/// broken plaster.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seam {
    /// Linear.
    pub color: [f32; 3],
    pub way: SeamWay,
    /// How much of it lies on what is below, and on the layer.
    pub sides: [f32; 2],
    /// Its size, the height over which it fades and how far it is moved, as heights of the layers.
    pub width: f32,
    pub softness: f32,
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeamWay {
    Multiply,
    Cover,
    /// Keeps the brightness of what is there.
    Recolour,
}

/// Stands for a metallic-roughness texture where the normal texture has that too: x and y of the
/// normal in red and green, the roughness in blue and the metalness in alpha.
pub const IN_RELIEF: &str = "in relief";

/// What to make of a material in place of its own textures.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Surface {
    pub base: Option<Bake>,
    pub level: Level,
    pub blending: Blending,
    pub relief: Option<Bake>,
    pub second: Option<(Bake, Layer)>,
    /// Over the first two, never without a second.
    pub third: Option<(Bake, Layer)>,
    /// Whether the seams of the upper layers keep to the masks of the tint.
    pub masked_seams: [bool; 2],
    pub placed: Placed,
    /// What the layers that are `apart` go by.
    pub apart: Option<Placed>,
    /// Scale and offset of the texture coordinates.
    pub uv: Option<[f32; 4]>,
    pub tint: Tint,
    pub paint: Paint,
}

/// A layer that lies on what faces a direction, as moss does on the top of a wall.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Facing {
    /// Of unit length, Z up.
    pub direction: [f32; 3],
    /// It reaches as far as the cosine of the angle is 1 less twice this,
    pub spread: f32,
    /// and fades out over twice this.
    pub softness: f32,
    /// How much the relief of the surface counts, 0 for not at all.
    pub relief: f32,
}

impl Surface {
    /// The textures of its layers, from below.
    pub fn bakes(&self) -> [Option<&Bake>; 3] {
        let above = [&self.second, &self.third].map(|l| l.as_ref().map(|(bake, _)| bake));
        [self.base.as_ref(), above[0], above[1]]
    }

    /// How far a layer covers a place painted with `weight` of it.
    pub fn covered(&self, weight: f32) -> f32 {
        match self.paint {
            // The ends of the range are reached a little before they are painted.
            Paint::Mixed => (weight * 1.1 - 0.05).clamp(0.0, 1.0),
            Paint::None | Paint::Product => weight,
        }
    }
}

/// How the colour factor of a material is to be used.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Tint {
    /// It colours the whole surface.
    #[default]
    Whole,
    /// This linear colour in its place, where the alpha of the base texture lets it.
    Masked([f32; 3]),
    /// The hue of the prop in place of the texture's own, to the same extent.
    Recoloured(Recolour),
    /// It is in the textures already.
    Baked,
}

/// What the colours of the vertices of a surface are for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Paint {
    /// Not for its colour. Plants keep there how they sway.
    #[default]
    None,
    /// They colour it as far as their alpha says.
    Mixed,
    /// They multiply its colour and opacity, unless they are all zero.
    Product,
}

impl Paint {
    /// What a vertex of colour `c` does to the surface, linear.
    pub fn tint(self, c: [f32; 4]) -> [f32; 4] {
        match self {
            Self::Mixed => {
                let [r, g, b] = [c[0], c[1], c[2]].map(|v| 1.0 + (v - 1.0) * c[3]);
                [r, g, b, 1.0]
            }
            Self::Product if c.iter().sum::<f32>() > 0.0 => c,
            Self::None | Self::Product => [1.0; 4],
        }
    }
}

/// How a prop colours an environment material: the texture keeps how bright it is and takes the
/// hue of the prop, the more so the stronger that is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Recolour {
    /// By this the luminance of the texture is multiplied, linear.
    pub by: [f32; 3],
    /// How much of the result is of that.
    pub amount: f32,
}

impl Recolour {
    /// None for a prop of no colour of its own. `tint` is linear.
    fn of(tint: [f32; 3], strength: f32) -> Option<Self> {
        let darkest = tint[0].min(tint[1]).min(tint[2]);
        let amount = (strength * (1.0 - darkest)).clamp(0.0, 1.0);
        if amount < 1.0 / 512.0 {
            return None;
        }
        let hue = tint.map(|c| c.max(0.001));
        let brightest = tint[0].max(tint[1]).max(tint[2]);
        // A dark prop darkens, and none brightens.
        let level = (1.0 / dot(hue, LUMINANCE)).min(3.0 * brightest / length(hue));
        Some(Self {
            by: hue.map(|c| c * level),
            amount,
        })
    }

    fn apply(&self, color: [f32; 3], mask: f32) -> [f32; 3] {
        let grey = dot(color, LUMINANCE);
        let amount = self.amount * mask;
        std::array::from_fn(|i| {
            (color[i] + (grey * self.by[i] - color[i]) * amount).clamp(0.0, 1.0)
        })
    }
}

/// Changes to all the colours of a texture alike, linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grade {
    brightness: f32,
    contrast: f32,
    saturation: f32,
    tint: [f32; 3],
}

impl Grade {
    const NONE: Self = Self {
        brightness: 1.0,
        contrast: 1.0,
        saturation: 1.0,
        tint: [1.0; 3],
    };

    /// `mean` is the mean colour of the texture, which contrast leaves as it is.
    fn apply(&self, color: [f32; 3], mean: [f32; 3]) -> [f32; 3] {
        if *self == Self::NONE {
            return color;
        }
        let bright: [f32; 3] = std::array::from_fn(|i| {
            ((color[i] - mean[i]) * self.contrast + mean[i]) * self.brightness
        });
        let grey = dot(bright, GRADE_WEIGHTS);
        let color = bright.map(|c| grey + (c - grey) * self.saturation);
        // The tint takes the place of the colour as far as it is one itself: grey changes nothing.
        let most = self.tint[0].max(self.tint[1]).max(self.tint[2]);
        let least = self.tint[0].min(self.tint[1]).min(self.tint[2]);
        let strength = if most > 0.0 { 1.0 - least / most } else { 0.0 };
        let (of_color, of_tint) = (dot(color, GRADE_WEIGHTS), dot(self.tint, GRADE_WEIGHTS));
        let grey = of_color + (of_tint - of_color) * strength * strength;
        std::array::from_fn(|i| {
            grey + (color[i] - of_color) * (1.0 - strength) + (self.tint[i] - of_tint) * strength
        })
    }
}

const LUMINANCE: [f32; 3] = [0.2125, 0.7154, 0.0721];
/// What the grading of the game takes for grey.
const GRADE_WEIGHTS: [f32; 3] = [0.0803, 0.9104, 0.0092];

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(v: [f32; 3]) -> f32 {
    dot(v, v).sqrt()
}

/// One texture made from others.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Bake {
    Colour {
        color: String,
        /// Red is the height, green masks the correction.
        height: Option<String>,
        correction: Correction,
        alpha: Alpha,
    },
    /// The normal, the roughness and the metalness of a packed normal and height texture, for a
    /// material whose metallic-roughness texture is [`IN_RELIEF`].
    Relief {
        normal: String,
        /// The roughness of a normal texture that has none.
        gloss: Option<String>,
        metal: Metal,
    },
    /// A colour with its tint where the red of a mask lets it, then graded. With a mask and no
    /// tint the mask becomes the alpha, for the renderer to do the same.
    Tinted {
        color: String,
        mask: Option<String>,
        /// Linear.
        tint: Option<[f32; 3]>,
        grade: Grade,
    },
    /// Dust on tinted glass. The alpha is how much of what is behind it is covered.
    Glass {
        dust: Option<String>,
        /// The dust where its alpha is 0 and where it is 1.
        range: [f32; 2],
        tint: Option<String>,
        /// Of the material and its prop, linear.
        factor: [f32; 3],
    },
    /// Windows with what is behind them painted on: a front with holes, and two layers seen
    /// through them.
    Panes {
        color: String,
        /// Red is where the front is.
        mask: String,
        /// Its alpha is where it covers the last one.
        behind: String,
        last: String,
        tint: Option<(String, [f32; 3])>,
    },
    /// A colour with the light it gives off added, as nothing else here gives light.
    Glowing {
        color: String,
        tint: Option<(String, [f32; 3])>,
        glow: String,
        /// Linear.
        by: [f32; 3],
        /// How much the colour itself dims the glow.
        through: f32,
    },
    /// One picture of a texture that holds the pictures of an animation in a grid.
    Frame {
        texture: String,
        /// Columns and rows.
        grid: [u32; 2],
        frame: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Metal {
    /// This much everywhere.
    Even(u8),
    /// What a channel of a texture says.
    Texture(String, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Alpha {
    /// The colour texture's own.
    Keep,
    /// How much colour a place takes from its material, vertices and prop.
    TintMask,
    /// How high the layer stands, which decides where the one above takes over.
    Height,
    /// The same from the green of a texture made for it.
    Threshold(String),
}

/// What an environment material does to the colours of a layer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Correction {
    /// Where the mask is, and where it is not.
    inside: Grade,
    outside: Grade,
    mask_brightness: f32,
    mask_contrast: f32,
    /// By its prop, where the mask is.
    prop: Option<Recolour>,
    /// Multiplies the rest at last, linear, to this extent where the mask is and is not.
    color: [f32; 3],
    colors: [f32; 2],
}

/// The parameters of a material as `extras.vmat` has them.
struct Params<'a>(&'a serde_json::Value);

impl Params<'_> {
    fn number(&self, kind: &str, key: &str) -> Option<f32> {
        let value = self.0.get(kind)?.get(key)?.as_f64()? as f32;
        value.is_finite().then_some(value)
    }

    fn float(&self, key: &str, default: f32) -> f32 {
        self.number("FloatParams", key).unwrap_or(default)
    }

    fn int(&self, key: &str) -> i32 {
        self.number("IntParams", key).unwrap_or(0.0) as i32
    }

    fn vector(&self, key: &str, default: [f32; 3]) -> [f32; 3] {
        let list = self.0.get("VectorParams").and_then(|list| list.get(key));
        std::array::from_fn(|i| {
            list.and_then(|v| v.get(i)?.as_f64())
                .map_or(default[i], |v| v as f32)
        })
    }

    fn texture(&self, key: &str) -> Option<String> {
        let path = self.0.get("TextureParams")?.get(key)?.as_str()?;
        (!path.is_empty()).then(|| path.to_string())
    }

    /// `layer` is the number at the end of the names, if they have one.
    fn grade(&self, layer: &str, tint: &str) -> Grade {
        let float = |name: &str| self.float(&format!("g_fTextureColor{name}{layer}"), 1.0);
        Grade {
            brightness: float("Brightness"),
            contrast: float("Contrast"),
            saturation: float("Saturation"),
            // Linear as it is, unlike other colours: turned from sRGB, the bricks on the ground of
            // Inferno are a far deeper red than in the game's own pictures.
            tint: self.vector(tint, [1.0; 3]),
        }
    }

    /// Without the colours of the prop and of the material itself.
    fn correction(&self, layer: u8, blends: bool) -> Correction {
        let grade = self.grade(&layer.to_string(), &format!("g_vTextureColorTint{layer}"));
        let mask = |name: &str| self.float(&format!("g_fTintMask{name}{layer}"), 1.0);
        // A material of one layer has it only where it says that it refers to another.
        let graded = blends || self.int("F_MATERIAL_REFERENCE") == 1;
        let everywhere = self.int(&format!("g_nColorCorrectionMode{layer}")) == 1;
        Correction {
            inside: if graded { grade } else { Grade::NONE },
            outside: if everywhere {
                Grade {
                    tint: [1.0; 3],
                    ..grade
                }
            } else {
                Grade::NONE
            },
            mask_brightness: mask("Brightness"),
            mask_contrast: mask("Contrast"),
            ..Correction::NONE
        }
    }

    /// How much of the colour of the material and its vertices a layer takes, where its mask is
    /// and is not.
    fn colors(&self, layer: u8, blends: bool) -> [f32; 2] {
        match self.int(&format!("g_nVertexColorMode{layer}")) {
            1 if blends => [1.0, 1.0],
            2 if blends => [0.0, 0.0],
            _ => [1.0, 0.0],
        }
    }

    /// The colour of the material itself, linear, and that of its prop, from their product.
    fn material_and_prop(&self, factor: [f32; 3]) -> ([f32; 3], Option<Recolour>) {
        let own = self.vector("g_vColorTint", [1.0; 3]).map(srgb_to_linear);
        let strength = self.float("g_flModelTintAmount", 1.0);
        if strength <= 0.0 {
            return (own, None);
        }
        let prop = std::array::from_fn(|i| {
            let factor = if own[i] > 0.0 {
                factor[i] / own[i]
            } else {
                1.0
            };
            (1.0 + (factor - 1.0) / strength).clamp(0.0, 1.0)
        });
        (own, Recolour::of(prop, strength))
    }

    fn facing(&self, layer: u8) -> Option<Facing> {
        if self.int(&format!("F_BLEND_BY_FACING_DIRECTION_{layer}")) == 0 {
            return None;
        }
        let direction = self.vector(&format!("g_vFacingDirection{layer}"), [0.0, 0.0, 1.0]);
        let length = length(direction);
        Some(Facing {
            direction: if length > 0.0 {
                direction.map(|c| c / length)
            } else {
                [0.0, 0.0, 1.0]
            },
            spread: self.float(&format!("g_flFacingDirectionMaskSpread{layer}"), 0.5),
            softness: self.float(&format!("g_vFacingDirectionMaskSoftness{layer}"), 0.1),
            relief: self.float(
                &format!("g_vFacingDirectionMaskNormalMapStrength{layer}"),
                1.0,
            ),
        })
    }

    fn level(&self, layer: u8) -> Level {
        Level {
            scale: self.float(&format!("g_flHeightMapScale{layer}"), 1.0),
            zero: self.float(&format!("g_flHeightMapZeroPoint{layer}"), 0.5),
        }
    }

    fn blending(&self) -> Blending {
        match self.int("F_USE_NEW_BLENDING") {
            1 => Blending::Heights,
            _ => Blending::Bands,
        }
    }

    fn softness(&self, layer: u8) -> f32 {
        self.float(&format!("g_flBlendSoftness{layer}"), 0.01)
            .clamp(1e-3, 1.0)
    }

    fn seam(&self, layer: u8) -> Option<Seam> {
        let named = |name: &str| format!("g_{name}{layer}");
        if self.int(&format!("F_BLEND_EFFECTS_{layer}")) != 1 {
            return None;
        }
        let color = self
            .vector(&named("vBorderTint"), [1.0; 3])
            .map(srgb_to_linear);
        let [below, above, _] = self.vector(&named("vBorderLayerAmount"), [1.0, 0.0, 0.0]);
        let (way, color) = match self.int(&format!("F_BORDER_BLEND_MODE_{layer}")) {
            1 => (SeamWay::Cover, color),
            2 => (SeamWay::Multiply, color.map(|c| c * 2.0)),
            3 => (SeamWay::Recolour, color),
            _ => (SeamWay::Multiply, color),
        };
        let seam = Seam {
            color,
            way,
            sides: [below, above].map(|side| side.clamp(0.0, 1.0)),
            width: self.float(&named("flBorderSpread"), 0.1),
            softness: self.float(&named("flBorderSoftness"), 0.1).max(0.0),
            offset: self.float(&named("flBorderOffset"), 0.0),
        };
        let changes = seam.sides != [0.0; 2] && (way != SeamWay::Multiply || color != [1.0; 3]);
        Some(seam).filter(|seam| changes && seam.width > 0.0)
    }

    fn seam_is_masked(&self, layer: u8) -> bool {
        self.number("IntParams", &format!("g_bBorderTintMask{layer}")) == Some(1.0)
    }

    fn placed(&self, layer: u8) -> Placed {
        match self.number("IntParams", &format!("g_nUVSet{layer}")) {
            Some(0.0) => Placed::World,
            Some(2.0) => Placed::Second,
            _ => Placed::First,
        }
    }

    fn uv(&self, layer: u8) -> [f32; 4] {
        let [u, v, _] = self.vector(&format!("g_vTexCoordScale{layer}"), [1.0; 3]);
        let [x, y, _] = self.vector(&format!("g_vTexCoordOffset{layer}"), [0.0; 3]);
        [u, v, x, y]
    }
}

/// How the glTF material `material` uses alpha, and its cutoff (glTF's default is 0.5). glTF has
/// no name for some of the ways that the game's own shaders have.
pub(crate) fn alpha_of(material: &serde_json::Value) -> (MaterialAlpha, f32) {
    let mode = match material.get("alphaMode").and_then(|v| v.as_str()) {
        Some("MASK") => MaterialAlpha::Mask,
        Some("BLEND") => MaterialAlpha::Blend,
        _ => MaterialAlpha::Opaque,
    };
    let cutoff = material.get("alphaCutoff").and_then(|v| v.as_f64());
    let cutoff = cutoff.unwrap_or(0.5) as f32;
    let Some(vmat) = material.pointer("/extras/vmat") else {
        return (mode, cutoff);
    };
    let params = Params(vmat);
    let shader = vmat.get("ShaderName").and_then(|name| name.as_str());
    let mode = match shader {
        Some(WATER | "csgo_water.vfx") => MaterialAlpha::Blend,
        Some(OVERLAY | "csgo_unlitgeneric.vfx") => match params.int("F_BLEND_MODE") {
            // Translucent, and one that first darkens and then adds.
            1 | 6 => MaterialAlpha::Blend,
            2 => {
                let cutoff = params.float("g_flAlphaTestReference", 0.5);
                return (MaterialAlpha::Mask, cutoff);
            }
            3 => MaterialAlpha::Modulate,
            4 => MaterialAlpha::Add,
            _ => mode,
        },
        _ if params.int("F_ADDITIVE_BLEND") == 1 => MaterialAlpha::Add,
        _ => mode,
    };
    (mode, cutoff)
}

/// Along which of its axes a texture of `material` ends with its last pixels, where others start
/// again: the horizon of a map has the sky above its mountains, and not their foot.
pub(crate) fn clamps(material: &serde_json::Value) -> [bool; 2] {
    let Some(vmat) = material.pointer("/extras/vmat") else {
        return [false; 2];
    };
    // 1 turns it round each time, 2 clamps and 3 shows a border.
    ["U", "V"].map(|axis| Params(vmat).int(&format!("g_nTextureAddressMode{axis}")) >= 2)
}

/// The colour and opacity to show the water of `material` with, if it is water. The game makes
/// them from the depth below each point, which is not known here: this is water of one depth.
pub(crate) fn water_color(material: &serde_json::Value) -> Option<[f32; 4]> {
    /// To the knees, in the hundreds of units that the shader counts in.
    const DEPTH: f32 = 0.4;
    /// What still water shows of the sky on average, linear.
    const SKY: [f32; 3] = [0.02, 0.032, 0.045];
    let vmat = material.pointer("/extras/vmat")?;
    if vmat.get("ShaderName")?.as_str()? != WATER {
        return None;
    }
    let params = Params(vmat);
    let fog = params
        .vector("g_vWaterFogColor", [0.5; 3])
        .map(srgb_to_linear);
    let strength = params.float("g_flWaterFogStrength", 0.5).max(0.0);
    let decay = params.float("g_flWaterDecayStrength", 8.0).max(0.0);
    // What of each colour comes back from below, and how much of the water is clouded.
    let left = params
        .vector("g_vWaterDecayColor", [1.0; 3])
        .map(|c| ((c - 1.0).min(0.0) * decay * DEPTH).exp());
    let clouded = 1.0 - (-DEPTH * strength).exp();
    let bright = (strength * 0.04).min(1.0);
    let lit: [f32; 3] = std::array::from_fn(|i| {
        let color = left[i] + (1.0 - left[i]) * bright;
        // The shader lights half of it by the sun and all of it by the sky.
        fog[i] * color * clouded * 0.6 + SKY[i]
    });
    let opacity = 1.0 - (1.0 - clouded) * (left[0] + left[1] + left[2]) / 3.0;
    let [r, g, b] = lit.map(|c| (c / opacity).min(1.0));
    Some([r, g, b, opacity.clamp(0.5, 0.97)])
}

/// `material` is one of the glTF materials heatel writes. Where it is `painted`, the vertices of
/// a mesh that has it have colours.
pub(crate) fn surface_of(
    material: &serde_json::Value,
    alpha: MaterialAlpha,
    painted: bool,
) -> Surface {
    let Some(vmat) = material.pointer("/extras/vmat") else {
        return Surface::default();
    };
    let params = Params(vmat);
    let shader = vmat.get("ShaderName").and_then(|name| name.as_str());
    let factor = material.pointer("/pbrMetallicRoughness/baseColorFactor");
    let factor = std::array::from_fn(|i| {
        let value = factor.and_then(|f| f.get(i)?.as_f64());
        value.map_or(1.0, |v| v as f32)
    });
    let mut surface = match shader {
        Some(ENVIRONMENT | ENVIRONMENT_BLEND) => {
            let blends = shader == Some(ENVIRONMENT_BLEND);
            environment(&params, blends, alpha, factor, painted)
        }
        Some(LIGHTMAPPED) if params.int("F_LAYERS") == 1 && alpha == MaterialAlpha::Opaque => {
            Surface {
                relief: relief(&params, "g_tLayer1NormalRoughness"),
                ..lightmapped_layers(&params).unwrap_or_default()
            }
        }
        Some(LIGHTMAPPED | "csgo_lightmapped_4wayblend.vfx") => Surface {
            relief: relief(&params, "g_tLayer1NormalRoughness"),
            ..plain(&params, alpha, factor)
        },
        Some(GLASS) => glass(&params, factor),
        Some(
            "csgo_complex.vfx"
            | "csgo_vertexlitgeneric.vfx"
            | FOLIAGE
            | "csgo_simple.vfx"
            | PANES
            | OVERLAY,
        ) => Surface {
            // What multiplies or adds is not lit.
            relief: relief(&params, "g_tNormal")
                .filter(|_| !matches!(alpha, MaterialAlpha::Modulate | MaterialAlpha::Add)),
            ..panes(&params, alpha, factor)
                .or_else(|| glowing(&params, alpha, factor))
                .or_else(|| {
                    let grades = matches!(shader, Some(FOLIAGE | OVERLAY));
                    grades.then(|| graded(&params, alpha, factor)).flatten()
                })
                .unwrap_or_else(|| plain(&params, alpha, factor))
        },
        Some("csgo_simple_2way_blend.vfx") => Surface {
            relief: relief(&params, "g_tNormalA"),
            ..plain(&params, alpha, factor)
        },
        _ => plain(&params, alpha, factor),
    };
    let paints = |flag| params.int(flag) == 1;
    if surface.paint == Paint::None
        && shader != Some(FOLIAGE)
        && (paints("F_VERTEX_COLOR") || paints("F_PAINT_VERTEX_COLORS"))
    {
        surface.paint = Paint::Product;
    }
    surface
}

/// A material that is a texture and a tint, or little more.
fn plain(params: &Params, alpha: MaterialAlpha, factor: [f32; 3]) -> Surface {
    match animation(params) {
        Some(frame) => Surface {
            base: Some(frame),
            ..Surface::default()
        },
        None => tint_mask(params, alpha, factor).unwrap_or_default(),
    }
}

/// The texture `key`, unless it is one that stands for none.
fn own_texture(params: &Params, key: &str) -> Option<String> {
    params
        .texture(key)
        .filter(|path| !path.starts_with(DEFAULTS))
}

/// Glass that is dusty or tinted. Other glass is [`GLASS_COLOR`] all over.
fn glass(params: &Params, factor: [f32; 3]) -> Surface {
    let amount = params.float("g_flModelTintAmount", 1.0);
    let factor = factor.map(|c| 1.0 + (c - 1.0) * amount);
    let [low, high, _] = params.vector("g_flTranslucencyRemap", [0.0, 1.0, 0.0]);
    let bake = Bake::Glass {
        dust: own_texture(params, "g_tGlassDust"),
        range: [low, high],
        tint: own_texture(params, "g_tGlassTintColor"),
        factor,
    };
    let clean = matches!(
        &bake,
        Bake::Glass {
            dust: None,
            tint: None,
            ..
        }
    ) && factor == [1.0; 3];
    Surface {
        base: (!clean).then_some(bake),
        tint: Tint::Baked,
        ..Surface::default()
    }
}

/// The tint of a prop with the mask that a bake is to put it on with, and what is left of it.
fn masked_tint(params: &Params, factor: [f32; 3]) -> (Option<(String, [f32; 3])>, Tint) {
    match own_texture(params, "g_tTintMask") {
        Some(mask) if factor != [1.0; 3] => (Some((mask, factor)), Tint::Baked),
        _ => (None, Tint::Whole),
    }
}

fn panes(params: &Params, alpha: MaterialAlpha, factor: [f32; 3]) -> Option<Surface> {
    let mask = own_texture(params, "g_tLayer0Mask")?;
    let (behind, last) = (
        params.texture("g_tLayer1Color")?,
        params.texture("g_tLayer2Color")?,
    );
    if alpha != MaterialAlpha::Opaque {
        return None;
    }
    let (masked, tint) = masked_tint(params, factor);
    Some(Surface {
        base: Some(Bake::Panes {
            color: params.texture("g_tColor")?,
            mask,
            behind,
            last,
            tint: masked,
        }),
        tint,
        ..Surface::default()
    })
}

fn glowing(params: &Params, alpha: MaterialAlpha, factor: [f32; 3]) -> Option<Surface> {
    if params.int("F_SELF_ILLUM") != 1
        || matches!(alpha, MaterialAlpha::Modulate | MaterialAlpha::Add)
    {
        return None;
    }
    let level = params.float("g_flSelfIllumScale", 1.0)
        * params.float("g_flSelfIllumBrightness", 0.0).exp2();
    let by = params
        .vector("g_vSelfIllumTint", [1.0; 3])
        .map(|c| srgb_to_linear(c) * level);
    let (masked, tint) = masked_tint(params, factor);
    Some(Surface {
        base: Some(Bake::Glowing {
            color: params.texture("g_tColor")?,
            tint: masked,
            glow: own_texture(params, "g_tSelfIllumMask")?,
            by,
            through: params.float("g_flSelfIllumAlbedoFactor", 1.0),
        }),
        tint,
        ..Surface::default()
    })
}

/// The relief of a shader that has its normal in the texture parameter `key`.
fn relief(params: &Params, key: &str) -> Option<Bake> {
    let own = |key: &str| own_texture(params, key);
    let even = to_byte(params.float("g_flMetalness", 0.0));
    Some(Bake::Relief {
        normal: own(key)?,
        gloss: own("g_tAnisoGloss"),
        metal: own("g_tMetalness").map_or(Metal::Even(even), |path| Metal::Texture(path, 0)),
    })
}

/// The shaders with a mask of its own for the tint, such as that of plants.
fn tint_mask(params: &Params, alpha: MaterialAlpha, factor: [f32; 3]) -> Option<Surface> {
    let mask = params.texture("g_tTintMask")?;
    // The game's own default is white: all of it is tinted.
    if factor == [1.0; 3] || mask.starts_with(DEFAULTS) {
        return None;
    }
    let tint = match alpha {
        MaterialAlpha::Opaque => Tint::Masked(factor),
        _ => Tint::Baked,
    };
    let base = Bake::Tinted {
        color: params.texture("g_tColor")?,
        mask: Some(mask),
        tint: (tint == Tint::Baked).then_some(factor),
        grade: Grade::NONE,
    };
    Some(Surface {
        base: Some(base),
        tint,
        ..Surface::default()
    })
}

/// Plants and overlays, whose colours are graded after they are tinted.
fn graded(params: &Params, alpha: MaterialAlpha, factor: [f32; 3]) -> Option<Surface> {
    let grade = params.grade("", "g_vTextureColorCorrectionTint");
    // An overlay that shows a layer of another material has none, and what multiplies what is
    // behind it is no colour.
    if grade == Grade::NONE
        || alpha == MaterialAlpha::Modulate
        || params.int("F_MATERIAL_REFERENCE") == 1
        || params.int("F_TEXTURE_ANIMATION") == 1
    {
        return None;
    }
    let tinted = factor != [1.0; 3];
    Some(Surface {
        base: Some(Bake::Tinted {
            color: params.texture("g_tColor")?,
            mask: own_texture(params, "g_tTintMask").filter(|_| tinted),
            tint: tinted.then_some(factor),
            grade,
        }),
        tint: if tinted { Tint::Baked } else { Tint::Whole },
        ..Surface::default()
    })
}

/// The first picture of an animated material, which stands for all of them.
fn animation(params: &Params) -> Option<Bake> {
    if params.int("F_TEXTURE_ANIMATION") != 1 {
        return None;
    }
    let [columns, rows, _] = params.vector("g_vAnimationGrid", [1.0; 3]);
    let grid = [columns, rows].map(|n| (n as u32).clamp(1, 64));
    let frame = params.float("g_flAnimationFrame", 0.0) as u32;
    let frames = params.int("g_nNumAnimationCells").max(1) as u32;
    (grid != [1, 1]).then_some(Bake::Frame {
        texture: params.texture("g_tColor")?,
        grid,
        frame: frame.min(frames.min(grid[0] * grid[1]) - 1),
    })
}

fn environment(
    params: &Params,
    blends: bool,
    alpha: MaterialAlpha,
    factor: [f32; 3],
    painted: bool,
) -> Surface {
    let texture = |name: &str, layer: u8| params.texture(&format!("g_t{name}{layer}"));
    let second = (blends && alpha == MaterialAlpha::Opaque)
        .then(|| texture("Color", 2))
        .flatten();
    let first_uv = params.uv(1);
    let placed = params.placed(1);
    let three = params.int("F_ENABLE_LAYER_3") == 1;
    // There is room for one other way to place textures; few materials have three.
    let apart = [2, 3]
        .into_iter()
        .filter(|layer| second.is_some() && (*layer == 2 || three))
        .map(|layer| params.placed(layer))
        .find(|other| *other != placed);
    let (own, prop) = params.material_and_prop(factor);
    // A layer may leave out the colour of the prop, and keep only that of the material.
    let prop = |layer| {
        let takes = params.number("IntParams", &format!("g_bModelTint{layer}")) != Some(0.0);
        prop.filter(|_| takes)
    };
    // The renderer puts one colour on where the alpha lets it, so that props of many colours
    // share a texture. What shows two layers has the height there, and few of these are tinted.
    let single = alpha == MaterialAlpha::Opaque && second.is_none();
    let tint = match prop(1) {
        Some(prop) if single && own == [1.0; 3] && !painted => Tint::Recoloured(prop),
        _ if single && (own != [1.0; 3] || painted) => Tint::Masked(own),
        _ => Tint::Baked,
    };
    let correction = |layer: u8| Correction {
        prop: prop(layer).filter(|_| !matches!(tint, Tint::Recoloured(_))),
        color: if tint == Tint::Baked { own } else { [1.0; 3] },
        colors: match tint {
            // The mask itself is wanted.
            Tint::Recoloured(_) => [1.0, 0.0],
            _ => params.colors(layer, blends),
        },
        ..params.correction(layer, blends)
    };
    let base = texture("Color", 1).map(|color| Bake::Colour {
        color,
        height: texture("Height", 1),
        correction: correction(1),
        alpha: match tint {
            _ if second.is_some() => Alpha::Height,
            Tint::Masked(_) | Tint::Recoloured(_) => Alpha::TintMask,
            Tint::Baked | Tint::Whole => Alpha::Keep,
        },
    });
    let tint = if base.is_some() { tint } else { Tint::Whole };
    let above = |color: String, layer: u8| {
        let bake = Bake::Colour {
            color,
            height: texture("Height", layer),
            correction: correction(layer),
            alpha: Alpha::Height,
        };
        let placed = params.placed(layer);
        let uv = params.uv(layer);
        let layer = Layer {
            texture: bake.name(),
            uv: if apart == Some(placed) {
                uv
            } else {
                uv_after(first_uv, uv)
            },
            apart: apart == Some(placed),
            tinted: 1.0,
            level: params.level(layer),
            softness: params.softness(layer),
            weight_below: params.float(&format!("g_flUnderlyingHeightMapInfluence{layer}"), 1.0),
            thinned: params.float(&format!("g_flMaskWithHeight{layer}"), 0.0),
            overlay: params.float(&format!("g_flColorOverlay{layer}"), 0.0),
            covers: params.float(&format!("g_flColorReplace{layer}"), 1.0),
            facing: params.facing(layer),
            seam: params.seam(layer),
        };
        (bake, layer)
    };
    let second = second
        .filter(|_| base.is_some())
        .map(|color| above(color, 2));
    let third = (second.is_some() && three)
        .then(|| texture("Color", 3))
        .flatten()
        .map(|color| above(color, 3));
    let relief = texture("Normal", 1).map(|normal| Bake::Relief {
        normal,
        gloss: None,
        metal: texture("Height", 1)
            .filter(|_| params.number("IntParams", "g_bMetalness1") != Some(0.0))
            .map_or(Metal::Even(0), |height| Metal::Texture(height, 3)),
    });
    Surface {
        // Without a correction, a mask or a layer the texture is as good as it is.
        base: base
            .filter(|bake| tint != Tint::Baked || second.is_some() || !bake.changes_nothing()),
        relief,
        second,
        third,
        masked_seams: [2, 3].map(|layer| params.seam_is_masked(layer)),
        placed,
        apart,
        uv: Some(first_uv).filter(|uv| *uv != [1.0, 1.0, 0.0, 0.0]),
        tint,
        paint: Paint::Mixed,
        level: params.level(1),
        blending: params.blending(),
    }
}

/// The shader of maps that were made for the game before this one, such as Mirage.
fn lightmapped_layers(params: &Params) -> Option<Surface> {
    let threshold = params
        .texture("g_tBlendModulation")
        .map_or(Alpha::Height, Alpha::Threshold);
    let plain = |color: String| Bake::Colour {
        color,
        height: None,
        correction: Correction::NONE,
        alpha: threshold.clone(),
    };
    let base = plain(params.texture("g_tColor")?);
    let second = plain(params.texture("g_tLayer2Color")?);
    let layer = Layer {
        texture: second.name(),
        uv: [1.0, 1.0, 0.0, 0.0],
        apart: false,
        tinted: 1.0,
        // Both textures keep the threshold, which is the paint that it takes. The ends of the
        // paint are left for the edge.
        level: Level {
            scale: -0.35,
            zero: 0.0,
        },
        softness: 0.15,
        weight_below: 1.0,
        thinned: 0.0,
        overlay: 0.0,
        covers: 1.0,
        facing: None,
        seam: None,
    };
    Some(Surface {
        base: Some(base),
        level: Level {
            scale: 0.35,
            zero: 0.0,
        },
        blending: Blending::Threshold,
        second: Some((second, layer)),
        ..Surface::default()
    })
}

/// The scale and offset that lead from coordinates changed by `first` to those of `second`.
fn uv_after(first: [f32; 4], second: [f32; 4]) -> [f32; 4] {
    let scale = |i: usize| {
        let by = if first[i] == 0.0 { 1.0 } else { first[i] };
        second[i] / by
    };
    let (u, v) = (scale(0), scale(1));
    [u, v, second[2] - first[2] * u, second[3] - first[3] * v]
}

impl Bake {
    /// Equal bakes have equal names, and are made once.
    pub fn name(&self) -> String {
        format!("{self:?}")
    }

    /// How many times larger than its result a texture is that this is made from.
    pub fn enlargement(&self) -> u32 {
        match self {
            Self::Frame { grid, .. } => grid[0].max(grid[1]),
            _ => 1,
        }
    }

    fn changes_nothing(&self) -> bool {
        matches!(self, Self::Colour { correction, .. } if correction.changes_nothing())
    }

    /// Whether the mask of the tint says how much of the colour of its vertices a layer takes.
    pub fn colors_by_mask(&self) -> bool {
        matches!(self, Self::Colour { correction, .. } if correction.colors[0] != correction.colors[1])
    }

    /// How much of the colour of its vertices a layer takes, where its mask is `mask`.
    pub fn colored(&self, mask: f32) -> f32 {
        match self {
            Self::Colour { correction, .. } => correction.colored(mask),
            _ => 1.0,
        }
    }

    /// The texture that has the mask of the tint in its green channel.
    pub fn mask_texture(&self) -> Option<&str> {
        match self {
            Self::Colour { height, .. } => height.as_deref(),
            _ => None,
        }
    }

    /// The mean of the mask of the tint, whose texture has these `greens`.
    pub fn mask(&self, greens: &Greens) -> f32 {
        let Self::Colour { correction, .. } = self else {
            return 1.0;
        };
        let count: u64 = greens.iter().sum();
        let sum: f64 = (0..=u8::MAX)
            .zip(greens)
            .map(|(green, count)| f64::from(correction.mask(green)) * *count as f64)
            .sum();
        if count == 0 {
            1.0
        } else {
            (sum / count as f64) as f32
        }
    }

    /// Makes the textures; `read` gives the size and RGBA pixels of a game texture.
    pub fn run(&self, read: impl Fn(&str) -> Option<Pixels>) -> Vec<MaterialTexture> {
        let texture = |name: String, role: &str, pixels: Pixels| MaterialTexture {
            name,
            width: pixels.width,
            height: pixels.height,
            rgba: pixels.rgba,
            role: role.to_string(),
        };
        match self {
            Self::Colour {
                color,
                height,
                correction,
                alpha,
            } => {
                let Some(mut color) = read(color) else {
                    return Vec::new();
                };
                let height = height.as_deref().and_then(&read);
                let threshold = match alpha {
                    Alpha::Threshold(path) => read(path),
                    _ => None,
                };
                let mean = (!self.changes_nothing()).then(|| color.mean());
                let (width, rows) = (color.width, color.height);
                for (i, px) in color.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let at = |other: &Option<Pixels>, none: [u8; 4]| {
                        let (x, y) = (i as u32 % width, i as u32 / width);
                        other.as_ref().map_or(none, |p| p.at(x, y, width, rows))
                    };
                    let [level, mask, ..] = at(&height, [128, 255, 0, 0]);
                    if let Some(mean) = mean {
                        let rgb = [px[0], px[1], px[2]];
                        let rgb = correction.apply(rgb, mask, mean);
                        px[..3].copy_from_slice(&rgb);
                    }
                    match alpha {
                        Alpha::Keep => {}
                        Alpha::TintMask => {
                            px[3] = to_byte(correction.colored(correction.mask(mask)));
                        }
                        Alpha::Height => px[3] = level,
                        Alpha::Threshold(_) => px[3] = at(&threshold, [0, 128, 0, 0])[1],
                    }
                }
                vec![texture(self.name(), "Colour", color)]
            }
            Self::Relief {
                normal,
                gloss,
                metal,
            } => {
                let Some(mut normal) = read(normal) else {
                    return Vec::new();
                };
                let metal = match metal {
                    Metal::Even(metal) => (*metal, None),
                    Metal::Texture(path, channel) => (0, read(path).map(|p| (p, *channel))),
                };
                // A texture of two channels has no roughness in the third.
                let gloss = normal
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[2] == 0)
                    .then(|| gloss.as_deref().and_then(&read));
                let (width, rows) = (normal.width, normal.height);
                for (i, px) in normal.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (i as u32 % width, i as u32 / width);
                    let rough = match &gloss {
                        None => px[2],
                        Some(gloss) => gloss
                            .as_ref()
                            .map_or(PLAIN_ROUGHNESS, |p| p.at(x, y, width, rows)[0]),
                    };
                    let metal = match &metal {
                        (_, Some((p, channel))) => p.at(x, y, width, rows)[*channel],
                        (metal, None) => *metal,
                    };
                    let [nx, ny, _] = half_octahedron_normal([px[0], px[1]]);
                    *px = [
                        to_byte(nx * 0.5 + 0.5),
                        to_byte(ny * 0.5 + 0.5),
                        rough,
                        metal,
                    ];
                }
                vec![texture(self.name(), "Normal", normal)]
            }
            Self::Tinted {
                color,
                mask,
                tint,
                grade,
            } => {
                let Some(mut color) = read(color) else {
                    return Vec::new();
                };
                let mask = match mask.as_deref().map(&read) {
                    Some(None) => return Vec::new(),
                    mask => mask.flatten(),
                };
                let mean = color.mean();
                let (width, rows) = (color.width, color.height);
                for (i, px) in color.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (i as u32 % width, i as u32 / width);
                    let mask = mask.as_ref().map(|p| p.at(x, y, width, rows)[0]);
                    if let (None, Some(mask)) = (tint, mask) {
                        px[3] = mask;
                    }
                    let by = f32::from(mask.unwrap_or(255)) / 255.0;
                    let tint = tint.map_or([1.0; 3], |tint| tint.map(|c| 1.0 + (c - 1.0) * by));
                    let rgb = std::array::from_fn(|c| linear_table()[usize::from(px[c])] * tint[c]);
                    let rgb = grade.apply(rgb, mean).map(srgb_byte);
                    px[..3].copy_from_slice(&rgb);
                }
                vec![texture(self.name(), "Colour", color)]
            }
            Self::Glass {
                dust,
                range: [low, high],
                tint,
                factor,
            } => {
                let dust = dust.as_deref().and_then(&read);
                let tint = tint.as_deref().and_then(&read);
                let (width, height) = match (&dust, &tint) {
                    (Some(p), _) | (None, Some(p)) => (p.width, p.height),
                    (None, None) => (1, 1),
                };
                let film = GLASS_COLOR[3];
                let pixel = |x: u32, y: u32| {
                    let at = |other: &Option<Pixels>, none: [u8; 4]| {
                        other.as_ref().map_or(none, |p| p.at(x, y, width, height))
                    };
                    let color = |px: [u8; 4], i: usize| linear_table()[usize::from(px[i])];
                    let (dust, tint) = (at(&dust, [255, 255, 255, 0]), at(&tint, [255; 4]));
                    let covers = low + (high - low) * f32::from(dust[3]) / 255.0;
                    let covers = covers.clamp(0.0, 1.0);
                    let tint: [f32; 3] =
                        std::array::from_fn(|i| (color(tint, i) * factor[i]).clamp(0.0, 1.0));
                    // What is behind is dimmed evenly, by the darkest channel. Of the others it
                    // lets more through; that much is added for something half bright.
                    let passes = tint[0].min(tint[1]).min(tint[2]);
                    let opacity = 1.0 - passes * (1.0 - film) * (1.0 - covers);
                    let rgb: [f32; 3] = std::array::from_fn(|i| {
                        let clean = (tint[i] - passes) * 0.5 * (1.0 - film) + GLASS_COLOR[i] * film;
                        (clean * (1.0 - covers) + color(dust, i) * covers) / opacity
                    });
                    let [r, g, b] = rgb.map(srgb_byte);
                    [r, g, b, to_byte(opacity)]
                };
                let rgba = (0..height)
                    .flat_map(|y| (0..width).map(move |x| (x, y)))
                    .flat_map(|(x, y)| pixel(x, y))
                    .collect();
                let pixels = Pixels {
                    width,
                    height,
                    rgba,
                };
                vec![texture(self.name(), "Colour", pixels)]
            }
            Self::Panes {
                color,
                mask,
                behind,
                last,
                tint,
            } => {
                let Some(mut color) = read(color) else {
                    return Vec::new();
                };
                // They are out of focus.
                let far = |path: &str| read(path).map(|p| p.blurred());
                let (mask, behind, last) = (read(mask), far(behind), far(last));
                let tint = tint
                    .as_ref()
                    .and_then(|(mask, by)| Some((read(mask)?, *by)));
                let (width, rows) = (color.width, color.height);
                for (i, px) in color.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (i as u32 % width, i as u32 / width);
                    let at = |other: &Option<Pixels>, none: [u8; 4]| {
                        other.as_ref().map_or(none, |p| p.at(x, y, width, rows))
                    };
                    let front = f32::from(at(&mask, [255; 4])[0]) / 255.0;
                    let behind = at(&behind, [0; 4]);
                    let last = at(&last, [0; 4]);
                    let covers = f32::from(behind[3]) / 255.0;
                    let tint = tinted(&tint, x, y, width, rows);
                    let rgb: [f32; 3] = std::array::from_fn(|c| {
                        let of = |px: &[u8; 4]| linear_table()[usize::from(px[c])];
                        let inside = of(&behind) * covers + of(&last) * (1.0 - covers);
                        of(px) * tint[c] * front + inside * (1.0 - front)
                    });
                    for (c, v) in px.iter_mut().zip(rgb) {
                        *c = srgb_byte(v);
                    }
                }
                vec![texture(self.name(), "Colour", color)]
            }
            Self::Glowing {
                color,
                tint,
                glow,
                by,
                through,
            } => {
                let Some(mut color) = read(color) else {
                    return Vec::new();
                };
                let glow = read(glow);
                let tint = tint
                    .as_ref()
                    .and_then(|(mask, by)| Some((read(mask)?, *by)));
                let (width, rows) = (color.width, color.height);
                for (i, px) in color.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (i as u32 % width, i as u32 / width);
                    let glow = glow.as_ref().map_or([0; 4], |p| p.at(x, y, width, rows));
                    let tint = tinted(&tint, x, y, width, rows);
                    let rgb: [f32; 3] = std::array::from_fn(|c| {
                        let color = linear_table()[usize::from(px[c])] * tint[c];
                        let glow = linear_table()[usize::from(glow[c])] * by[c];
                        color + glow * (1.0 + (color - 1.0) * through)
                    });
                    // What is brighter than white keeps its hue.
                    let over = rgb[0].max(rgb[1]).max(rgb[2]).max(1.0);
                    for (c, v) in px.iter_mut().zip(rgb) {
                        *c = srgb_byte(v / over);
                    }
                }
                vec![texture(self.name(), "Colour", color)]
            }
            Self::Frame {
                texture: path,
                grid,
                frame,
            } => {
                let Some(all) = read(path) else {
                    return Vec::new();
                };
                let one = all.part(*grid, [frame % grid[0], frame / grid[0]]);
                vec![texture(self.name(), "Colour", one)]
            }
        }
    }
}

/// What a tint does at a place of a picture of `width` by `height`, where its mask is red.
fn tinted(tint: &Option<(Pixels, [f32; 3])>, x: u32, y: u32, width: u32, height: u32) -> [f32; 3] {
    let Some((mask, by)) = tint else {
        return [1.0; 3];
    };
    let mask = f32::from(mask.at(x, y, width, height)[0]) / 255.0;
    by.map(|by| 1.0 + (by - 1.0) * mask)
}

#[derive(Clone)]
pub(crate) struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// How many pixels of a texture have each value in the green channel.
pub(crate) type Greens = [u64; 256];

impl Pixels {
    pub fn greens(&self) -> Greens {
        let mut greens = [0; 256];
        for px in self.rgba.as_chunks::<4>().0 {
            greens[usize::from(px[1])] += 1;
        }
        greens
    }
}

/// Of a surface whose material does not say.
const PLAIN_ROUGHNESS: u8 = 200;

impl Pixels {
    /// The mean colour, linear.
    fn mean(&self) -> [f32; 3] {
        let pixels = self.rgba.as_chunks::<4>().0;
        let mut counts = [[0u32; 256]; 3];
        for px in pixels {
            for (counts, value) in counts.iter_mut().zip(px) {
                counts[usize::from(*value)] += 1;
            }
        }
        counts.map(|counts| {
            let sum: f64 = counts
                .iter()
                .zip(linear_table())
                .map(|(count, value)| f64::from(*count) * f64::from(*value))
                .sum();
            (sum / pixels.len().max(1) as f64) as f32
        })
    }

    /// Each pixel the mean of the four by four around it, as the texture repeats. Colours are
    /// averaged as light.
    fn blurred(&self) -> Self {
        const REACH: usize = 4;
        let (width, height) = (self.width as usize, self.height as usize);
        let pixels = self.rgba.as_chunks::<4>().0;
        if pixels.len() != width * height {
            return self.clone();
        }
        let table = linear_table();
        let start: Vec<[f32; 4]> = pixels
            .iter()
            .map(|px| {
                let [r, g, b] = [px[0], px[1], px[2]].map(|c| table[usize::from(c)]);
                [r, g, b, f32::from(px[3]) / 255.0]
            })
            .collect();
        let mean = |values: &[[f32; 4]], at: &dyn Fn(usize) -> usize| {
            let sum = (0..REACH).fold([0.0; 4], |sum, i| {
                let value = values[at(i)];
                std::array::from_fn(|c| sum[c] + value[c])
            });
            sum.map(|c: f32| c / REACH as f32)
        };
        let along: Vec<[f32; 4]> = (0..start.len())
            .map(|i| {
                let (row, x) = (i - i % width, i % width);
                mean(&start, &|by| {
                    row + (x + width * REACH + by - REACH / 2) % width
                })
            })
            .collect();
        let rgba = (0..along.len())
            .flat_map(|i| {
                let (y, x) = (i / width, i % width);
                let [r, g, b, a] = mean(&along, &|by| {
                    (y + height * REACH + by - REACH / 2) % height * width + x
                });
                [srgb_byte(r), srgb_byte(g), srgb_byte(b), to_byte(a)]
            })
            .collect();
        Self { rgba, ..*self }
    }

    /// The part at column and row `at` of a picture divided into `grid`.
    fn part(&self, grid: [u32; 2], at: [u32; 2]) -> Self {
        let (width, height) = (
            (self.width / grid[0]).max(1),
            (self.height / grid[1]).max(1),
        );
        let (left, top) = (at[0] * width, at[1] * height);
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (left + x, top + y)))
            .flat_map(|(x, y)| self.at(x, y, self.width, self.height))
            .collect();
        Self {
            width,
            height,
            rgba,
        }
    }

    /// The pixel at the place that `x`, `y` have in a picture of `width` by `height`.
    fn at(&self, x: u32, y: u32, width: u32, height: u32) -> [u8; 4] {
        let along = |at: u32, of: u32, own: u32| {
            (u64::from(at) * u64::from(own) / u64::from(of.max(1))).min(u64::from(own.max(1)) - 1)
        };
        let row = along(y, height, self.height) * u64::from(self.width);
        let i = (row + along(x, width, self.width)) as usize;
        self.rgba
            .as_chunks::<4>()
            .0
            .get(i)
            .copied()
            .unwrap_or_default()
    }
}

impl Correction {
    const NONE: Self = Self {
        inside: Grade::NONE,
        outside: Grade::NONE,
        mask_brightness: 1.0,
        mask_contrast: 1.0,
        prop: None,
        color: [1.0; 3],
        colors: [1.0, 0.0],
    };

    fn changes_nothing(&self) -> bool {
        self.inside == Grade::NONE
            && self.outside == Grade::NONE
            && self.prop.is_none()
            && self.color == [1.0; 3]
    }

    fn mask(&self, texel: u8) -> f32 {
        let mask = f32::from(texel) / 255.0 * self.mask_brightness;
        ((mask - 0.5) * self.mask_contrast + 0.5).clamp(0.0, 1.0)
    }

    /// How much colour the material and its vertices give a place.
    fn colored(&self, mask: f32) -> f32 {
        self.colors[1] + (self.colors[0] - self.colors[1]) * mask
    }

    /// `mean` is the mean colour of the whole texture, linear.
    fn apply(&self, srgb: [u8; 3], mask: u8, mean: [f32; 3]) -> [u8; 3] {
        let color = srgb.map(|c| linear_table()[usize::from(c)]);
        let mask = self.mask(mask);
        let (inside, outside) = (
            self.inside.apply(color, mean),
            self.outside.apply(color, mean),
        );
        let mut color: [f32; 3] =
            std::array::from_fn(|i| outside[i] + (inside[i] - outside[i]) * mask);
        if let Some(prop) = &self.prop {
            color = prop.apply(color, mask);
        }
        let colored = self.colored(mask);
        std::array::from_fn(|i| srgb_byte(color[i] * (1.0 + (self.color[i] - 1.0) * colored)))
    }
}

fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

pub(crate) fn srgb_byte(linear: f32) -> u8 {
    const STEPS: usize = 8192;
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let encode = |c: f32| {
            if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        };
        (0..=STEPS)
            .map(|i| to_byte(encode(i as f32 / STEPS as f32)))
            .collect()
    });
    table[(linear.clamp(0.0, 1.0) * STEPS as f32).round() as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn material(shader: &str, extra: serde_json::Value) -> serde_json::Value {
        let mut vmat = json!({ "ShaderName": shader });
        for (key, value) in extra.as_object().unwrap() {
            vmat[key] = value.clone();
        }
        json!({ "extras": { "vmat": vmat } })
    }

    /// Of a mesh whose vertices are white.
    fn surface_of(material: &serde_json::Value, alpha: MaterialAlpha) -> Surface {
        super::surface_of(material, alpha, false)
    }

    fn one_pixel(rgba: [u8; 4]) -> Option<Pixels> {
        Some(Pixels {
            width: 1,
            height: 1,
            rgba: rgba.to_vec(),
        })
    }

    /// The tint of a texture is linear, and takes the place of its colour as far as it is one.
    #[test]
    fn a_pure_tint_is_the_colour_of_its_texture() {
        let tinted = |tint: [f32; 3]| {
            let ground = material(
                ENVIRONMENT_BLEND,
                json!({
                    "VectorParams": { "g_vTextureColorTint1": tint },
                    "TextureParams": { "g_tColor1": "c", "g_tColor2": "c" },
                }),
            );
            let surface = surface_of(&ground, MaterialAlpha::Opaque);
            let made = surface.base.unwrap().run(|path| match path {
                "c" => one_pixel([90, 120, 30, 7]),
                _ => None,
            });
            <[u8; 4]>::try_from(&made[0].rgba[..]).unwrap()
        };
        assert_eq!(tinted([0.5, 0.25, 0.0])[..3], [188, 137, 0]);
        assert_eq!(tinted([0.5; 3])[..3], [90, 120, 30], "grey is no colour");
    }

    /// The second layer of Train's walls is the brick texture of the first, turned to paint.
    #[test]
    fn a_second_layer_of_the_same_bricks_becomes_paint() {
        let wall = material(
            ENVIRONMENT_BLEND,
            json!({
                "FloatParams": {
                    "g_fTextureColorBrightness2": 3.04,
                    "g_fTextureColorContrast2": 0.279,
                    "g_fTextureColorSaturation2": 0.218,
                    "g_flBlendSoftness2": 0.005,
                },
                "VectorParams": { "g_vTexCoordScale2": [2.0, 2.0, 0.0, 0.0] },
                "TextureParams": {
                    "g_tColor1": "brick", "g_tColor2": "brick", "g_tHeight1": "h", "g_tHeight2": "h",
                    "g_tNormal1": "n",
                },
            }),
        );
        let surface = surface_of(&wall, MaterialAlpha::Opaque);
        let (paint, layer) = surface.second.unwrap();
        assert_eq!(layer.uv, [2.0, 2.0, 0.0, 0.0]);
        assert_eq!(layer.texture, paint.name());
        let read = |path: &str| match path {
            "brick" => one_pixel([146, 100, 90, 240]),
            "h" => one_pixel([255, 255, 0, 0]),
            _ => one_pixel([128, 128, 214, 255]),
        };
        let made = |bake: &Bake| {
            let texture = &bake.run(read)[0];
            [0, 1, 2, 3].map(|i| i32::from(texture.rgba[i]))
        };
        let brick = made(&surface.base.unwrap());
        let paint = made(&paint);
        assert_eq!(brick[..3], [146, 100, 90]);
        assert!(paint[0] > 160 && paint[0] - paint[2] < 25, "{paint:?}");
        assert_eq!((brick[3], paint[3]), (255, 255), "both are high");
        let relief = surface.relief.unwrap().run(read);
        assert_eq!(relief[0].rgba, [128, 128, 214, 0]);
    }

    #[test]
    fn what_the_mask_leaves_out_keeps_its_colour() {
        let steel = material(
            ENVIRONMENT,
            json!({
                "IntParams": { "F_MATERIAL_REFERENCE": 1 },
                "FloatParams": { "g_fTextureColorBrightness1": -1.358 },
                "TextureParams": { "g_tColor1": "c", "g_tHeight1": "h" },
            }),
        );
        let bake = surface_of(&steel, MaterialAlpha::Opaque).base.unwrap();
        for (mask, expected) in [(0, [120, 110, 100]), (255, [0, 0, 0])] {
            let read = |path: &str| match path {
                "c" => one_pixel([120, 110, 100, 77]),
                _ => one_pixel([0, mask, 0, 0]),
            };
            let made = bake.run(read);
            assert_eq!(made[0].rgba[..3], expected);
            assert_eq!(made[0].rgba[3], 77);
        }
        // The game does not look at it where the material says nothing of another.
        let mut plain = steel;
        plain["extras"]["vmat"]["IntParams"] = json!({});
        assert_eq!(surface_of(&plain, MaterialAlpha::Opaque).base, None);
    }

    /// The tank wagons of Train were black: their contrast went round half white, and they are
    /// darker than that. It leaves the mean of the texture as it is.
    #[test]
    fn contrast_parts_colours_from_their_mean() {
        let grade = Grade {
            contrast: 3.0,
            ..Grade::NONE
        };
        let mean = [0.1, 0.05, 0.04];
        let same = grade.apply(mean, mean);
        for (same, mean) in same.iter().zip(mean) {
            assert!((same - mean).abs() < 1e-6);
        }
        let [brighter, ..] = grade.apply([0.12, 0.05, 0.04], mean);
        assert!((brighter - 0.16).abs() < 1e-6);
        let made = Bake::Colour {
            color: "c".into(),
            height: None,
            correction: Correction {
                inside: grade,
                ..Correction::NONE
            },
            alpha: Alpha::Keep,
        }
        .run(|_| {
            Some(Pixels {
                width: 2,
                height: 1,
                rgba: vec![60, 60, 60, 255, 80, 80, 80, 255],
            })
        });
        let (dark, bright) = (made[0].rgba[0], made[0].rgba[4]);
        assert!(
            (20..30).contains(&dark) && (90..110).contains(&bright),
            "{dark} {bright}"
        );
    }

    /// The plaster of Ancient's rooms is grey in the texture, and red as far as the red is one.
    #[test]
    fn a_grade_takes_the_place_of_the_colour_as_far_as_it_is_one() {
        let tint = |tint| Grade {
            tint,
            ..Grade::NONE
        };
        let plaster = [0.53, 0.52, 0.48];
        let kept = tint([0.3; 3]).apply(plaster, plaster);
        for (kept, plaster) in kept.iter().zip(plaster) {
            assert!((kept - plaster).abs() < 1e-6, "grey is no colour");
        }
        let pure = tint([0.5, 0.0, 0.0]).apply(plaster, [0.0; 3]);
        assert!((pure[0] - 0.5).abs() < 1e-6 && pure[1].abs() < 1e-6 && pure[2].abs() < 1e-6);
        let red = tint([0.45, 0.12, 0.08]).apply(plaster, plaster);
        assert!(
            red[0] > red[1] * 2.0 && red[1] > red[2] && red[0] < 0.53,
            "{red:?}"
        );
    }

    #[test]
    fn trees_and_overlays_are_graded_after_their_tint() {
        let tree = |shader: &str, int: &str| {
            let mut tree = material(
                shader,
                json!({
                    "IntParams": { int: 1 },
                    "FloatParams": { "g_fTextureColorSaturation": 0.0 },
                    "TextureParams": { "g_tColor": "c", "g_tTintMask": "m" },
                }),
            );
            tree["pbrMetallicRoughness"] = json!({ "baseColorFactor": [0.0, 1.0, 0.0, 1.0] });
            tree
        };
        let surface = surface_of(&tree(FOLIAGE, "F_ALPHA_TEST"), MaterialAlpha::Mask);
        assert_eq!(surface.tint, Tint::Baked);
        let made = surface.base.unwrap().run(|path| match path {
            "c" => one_pixel([200, 100, 50, 9]),
            _ => one_pixel([255, 0, 0, 0]),
        });
        let [r, g, b, a] = made[0].rgba[..] else {
            panic!()
        };
        assert!(
            r == g && g == b && (90..100).contains(&g) && a == 9,
            "{r} {g} {b}"
        );
        let shown = tree(OVERLAY, "F_MATERIAL_REFERENCE");
        let surface = surface_of(&shown, MaterialAlpha::Blend);
        assert!(matches!(
            surface.base,
            Some(Bake::Tinted {
                grade: Grade::NONE,
                ..
            })
        ));
    }

    /// Ancient's moss is painted over whole walls and kept off them by the shader.
    #[test]
    fn moss_lies_on_what_faces_up() {
        for layer in [2, 3] {
            let moss = |facing: i32| {
                let moss = material(
                    ENVIRONMENT_BLEND,
                    json!({
                        "IntParams": {
                            "F_ENABLE_LAYER_3": 1,
                            format!("F_BLEND_BY_FACING_DIRECTION_{layer}"): facing,
                        },
                        "FloatParams": {
                            format!("g_flFacingDirectionMaskSpread{layer}"): 0.33,
                            format!("g_vFacingDirectionMaskNormalMapStrength{layer}"): 2.0,
                        },
                        "TextureParams": { "g_tColor1": "a", "g_tColor2": "b", "g_tColor3": "c" },
                    }),
                );
                let surface = surface_of(&moss, MaterialAlpha::Opaque);
                let mut facing = [surface.second, surface.third].map(|l| l.unwrap().1.facing);
                let own = facing[layer - 2].take();
                assert_eq!(facing, [None; 2], "the other layer lies everywhere");
                own
            };
            assert_eq!(moss(0), None);
            let expected = Facing {
                direction: [0.0, 0.0, 1.0],
                spread: 0.33,
                softness: 0.1,
                relief: 2.0,
            };
            assert_eq!(moss(1), Some(expected));
        }
    }

    fn layers_of(vmat: serde_json::Value) -> Surface {
        let mut vmat = vmat;
        vmat["TextureParams"] = json!({ "g_tColor1": "a", "g_tColor2": "b", "g_tColor3": "c" });
        surface_of(&material(ENVIRONMENT_BLEND, vmat), MaterialAlpha::Opaque)
    }

    #[test]
    fn layers_keep_the_heights_of_their_material() {
        let surface = layers_of(json!({
            "IntParams": { "F_USE_NEW_BLENDING": 1 },
            "FloatParams": {
                "g_flHeightMapScale1": -0.5, "g_flHeightMapZeroPoint1": 0.25,
                "g_flHeightMapScale2": -1.5, "g_flBlendSoftness2": 0.01,
                "g_flUnderlyingHeightMapInfluence2": -1.2, "g_flMaskWithHeight2": 0.5,
                "g_flColorOverlay2": 1.0, "g_flColorReplace2": 0.0,
            },
        }));
        let level = |scale, zero| Level { scale, zero };
        assert_eq!(surface.blending, Blending::Heights);
        assert_eq!(surface.level, level(-0.5, 0.25));
        let layer = surface.second.unwrap().1;
        assert_eq!(layer.level, level(-1.5, 0.5));
        assert_eq!((layer.weight_below, layer.thinned), (-1.2, 0.5));
        assert_eq!((layer.overlay, layer.covers), (1.0, 0.0));
        assert_eq!(layer.softness, 0.01);
        let plain = layers_of(json!({}));
        assert_eq!(plain.blending, Blending::Bands);
        let layer = plain.second.unwrap().1;
        assert_eq!((layer.overlay, layer.covers, layer.seam), (0.0, 1.0, None));
    }

    #[test]
    fn a_seam_is_drawn_where_the_material_has_one() {
        let seam = |ints: serde_json::Value| {
            let mut ints = ints;
            ints["F_BLEND_EFFECTS_2"] = json!(1);
            let wall = layers_of(json!({
                "IntParams": ints,
                "FloatParams": { "g_flBorderSpread2": 0.6 },
                "VectorParams": {
                    "g_vBorderTint2": [1.0, 0.5, 0.0, 0.0],
                    "g_vBorderLayerAmount2": [0.8, 0.1, 0.0, 0.0],
                },
            }));
            wall.second.unwrap().1.seam
        };
        let dark = seam(json!({})).unwrap();
        assert_eq!(
            (dark.way, dark.sides, dark.width),
            (SeamWay::Multiply, [0.8, 0.1], 0.6)
        );
        assert!((dark.color[1] - 0.214).abs() < 1e-3, "it is stored as sRGB");
        let twice = seam(json!({ "F_BORDER_BLEND_MODE_2": 2 })).unwrap();
        assert_eq!((twice.way, twice.color[0]), (SeamWay::Multiply, 2.0));
        let way = |mode: i32| seam(json!({ "F_BORDER_BLEND_MODE_2": mode })).unwrap().way;
        assert_eq!((way(1), way(3)), (SeamWay::Cover, SeamWay::Recolour));
        let masked = layers_of(json!({ "IntParams": { "g_bBorderTintMask3": 1 } }));
        assert_eq!(masked.masked_seams, [false, true]);
        // White does not change what it multiplies.
        let white = layers_of(json!({ "IntParams": { "F_BLEND_EFFECTS_2": 1 } }));
        assert_eq!(white.second.unwrap().1.seam, None);
    }

    /// The trims of Cache go by the second coordinates of their vertices, the stairs of Ancient have
    /// moss that goes by the world.
    #[test]
    fn layers_go_by_the_coordinates_they_ask_for() {
        let look = |sets: [i32; 3]| {
            let [first, second, third] = sets;
            let surface = layers_of(json!({
                "IntParams": {
                    "F_ENABLE_LAYER_3": 1,
                    "g_nUVSet1": first, "g_nUVSet2": second, "g_nUVSet3": third,
                },
                "VectorParams": {
                    "g_vTexCoordScale1": [2.0, 2.0, 0.0, 0.0],
                    "g_vTexCoordScale2": [4.0, 4.0, 0.0, 0.0],
                    "g_vTexCoordScale3": [4.0, 4.0, 0.0, 0.0],
                },
            }));
            let layers = [surface.second, surface.third]
                .map(|layer| layer.map(|(_, layer)| (layer.apart, layer.uv[0])).unwrap());
            (surface.placed, surface.apart, layers)
        };
        use Placed::{First, Second, World};
        // Those that go with the first layer start from its coordinates, which are scaled already.
        let (with, apart) = ((false, 2.0), (true, 4.0));
        assert_eq!(look([1, 1, 1]), (First, None, [with, with]));
        assert_eq!(look([2, 2, 2]), (Second, None, [with, with]));
        assert_eq!(look([1, 1, 0]), (First, Some(World), [with, apart]));
        assert_eq!(look([1, 2, 1]), (First, Some(Second), [apart, with]));
        assert_eq!(look([2, 1, 1]), (Second, Some(First), [apart, apart]));
    }

    /// Train's brick building is plaster, dirt and, painted over both, brick.
    #[test]
    fn a_third_layer_comes_over_the_second() {
        let building = |ints: serde_json::Value, textures: serde_json::Value| {
            let building = material(
                ENVIRONMENT_BLEND,
                json!({
                    "IntParams": ints,
                    "FloatParams": {
                        "g_flBlendSoftness3": 0.2,
                        "g_fTextureColorBrightness3": 0.5,
                        "g_flHeightMapScale3": 0.5,
                    },
                    "VectorParams": {
                        "g_vTexCoordScale1": [2.0, 2.0, 0.0, 0.0],
                        "g_vTexCoordScale3": [3.0, 1.0, 0.0, 0.0],
                    },
                    "TextureParams": textures,
                }),
            );
            surface_of(&building, MaterialAlpha::Opaque)
        };
        let textures = json!({
            "g_tColor1": "plaster", "g_tColor2": "dirt", "g_tColor3": "brick", "g_tHeight3": "h",
        });
        let surface = building(json!({ "F_ENABLE_LAYER_3": 1 }), textures.clone());
        let (brick, layer) = surface.third.unwrap();
        assert_eq!(layer.texture, brick.name());
        assert_eq!(layer.uv, [1.5, 0.5, 0.0, 0.0]);
        assert_eq!((layer.level.scale, layer.softness), (0.5, 0.2));
        let made = brick.run(|path| match path {
            "brick" => one_pixel([200, 200, 200, 9]),
            // As high as it gets, all of it under the mask.
            "h" => one_pixel([255, 255, 0, 0]),
            _ => None,
        });
        // Half of the light, and the height as it is.
        let [r, .., height] = made[0].rgba[..] else {
            panic!("no pixel");
        };
        assert!((146..=147).contains(&r), "{r}");
        assert_eq!(height, 255);
        assert_eq!(building(json!({}), textures).third, None);
        let without = json!({ "g_tColor1": "plaster", "g_tColor3": "brick" });
        let surface = building(json!({ "F_ENABLE_LAYER_3": 1 }), without);
        assert_eq!((surface.second, surface.third), (None, None));
    }

    #[test]
    fn vertices_colour_what_their_material_lets_them() {
        let paint = [0.5, 0.25, 1.0, 0.5];
        assert_eq!(Paint::Mixed.tint(paint), [0.75, 0.625, 1.0, 1.0]);
        assert_eq!(Paint::Product.tint(paint), paint);
        assert_eq!(Paint::Product.tint([0.0; 4]), [1.0; 4], "nobody painted it");
        assert_eq!(Paint::None.tint(paint), [1.0; 4]);
        let wall = |mode: i32| {
            material(
                ENVIRONMENT_BLEND,
                json!({
                    "IntParams": { "g_nVertexColorMode1": mode },
                    "VectorParams": { "g_vColorTint": [1.0, 0.0, 0.0, 0.0] },
                    "TextureParams": { "g_tColor1": "c", "g_tColor2": "c", "g_tHeight1": "h" },
                }),
            )
        };
        // Half of the first layer is in the mask of its colours, or the mode says all or nothing.
        let read = |path: &str| match path {
            "h" => Some(Pixels {
                width: 2,
                height: 1,
                rgba: vec![9, 0, 9, 9, 9, 255, 9, 9],
            }),
            _ => Some(Pixels {
                width: 2,
                height: 1,
                rgba: vec![255; 8],
            }),
        };
        for (mode, expected, reds) in [(0, 0.5, [255, 0]), (1, 1.0, [0, 0]), (2, 0.0, [255, 255])] {
            let first = surface_of(&wall(mode), MaterialAlpha::Opaque).base.unwrap();
            let greens = read(first.mask_texture().unwrap()).unwrap().greens();
            assert_eq!(first.colored(first.mask(&greens)), expected);
            let made = first.run(read);
            assert_eq!([made[0].rgba[1], made[0].rgba[5]], reds);
        }
        let mut one = wall(0);
        one["extras"]["vmat"]["ShaderName"] = json!(ENVIRONMENT);
        one["extras"]["vmat"]["VectorParams"] = json!({});
        assert_eq!(surface_of(&one, MaterialAlpha::Opaque).base, None);
        let painted = super::surface_of(&one, MaterialAlpha::Opaque, true);
        assert_eq!(
            (painted.tint, painted.paint),
            (Tint::Masked([1.0; 3]), Paint::Mixed)
        );
        let made = painted.base.unwrap().run(read);
        assert_eq!([made[0].rgba[3], made[0].rgba[7]], [0, 255]);
    }

    #[test]
    fn the_horizon_does_not_start_again_above_itself() {
        let hills = |ints| {
            clamps(&material(
                "csgo_unlitgeneric.vfx",
                json!({ "IntParams": ints }),
            ))
        };
        assert_eq!(hills(json!({})), [false; 2]);
        assert_eq!(hills(json!({ "g_nTextureAddressModeV": 2 })), [false, true]);
        assert_eq!(hills(json!({ "g_nTextureAddressModeU": 1 })), [false; 2]);
        assert_eq!(clamps(&json!({})), [false; 2]);
    }

    /// Train's passenger car: the paint is grey in the texture and takes the colour of the prop,
    /// the stripe beside it does not.
    #[test]
    fn a_prop_is_tinted_where_the_mask_says() {
        let mut car = material(
            ENVIRONMENT,
            json!({ "TextureParams": { "g_tColor1": "c", "g_tHeight1": "h" } }),
        );
        car["pbrMetallicRoughness"] = json!({ "baseColorFactor": [0.05, 0.13, 0.06, 1.0] });
        let surface = surface_of(&car, MaterialAlpha::Opaque);
        let Tint::Recoloured(green) = surface.tint else {
            panic!("{:?}", surface.tint);
        };
        assert!((green.amount - 0.95).abs() < 1e-6);
        // As bright as its strongest colour allows, and of its hue.
        assert!(
            (dot(green.by, LUMINANCE) - 0.2775).abs() < 1e-3,
            "{green:?}"
        );
        assert!((green.by[1] / green.by[0] - 2.6).abs() < 1e-3);
        for mask in [0, 255] {
            let made = surface.base.as_ref().unwrap().run(|path| match path {
                "c" => one_pixel([200, 201, 202, 9]),
                _ => one_pixel([0, mask, 0, 0]),
            });
            assert_eq!(made[0].rgba, [200, 201, 202, mask]);
        }
        // It may also refuse the tint.
        car["extras"]["vmat"]["IntParams"] = json!({ "g_bModelTint1": 0 });
        let surface = surface_of(&car, MaterialAlpha::Opaque);
        assert_eq!((surface.tint, surface.base), (Tint::Baked, None));
        car["extras"]["vmat"]["IntParams"] = json!({});
        // With another layer the tint goes into the textures, as the alpha has the height.
        car["extras"]["vmat"]["ShaderName"] = json!(ENVIRONMENT_BLEND);
        car["extras"]["vmat"]["TextureParams"]["g_tColor2"] = json!("c");
        let surface = surface_of(&car, MaterialAlpha::Opaque);
        assert_eq!(surface.tint, Tint::Baked);
        let made = surface
            .second
            .unwrap()
            .0
            .run(|_| one_pixel([255, 255, 255, 255]));
        assert_eq!(made[0].rgba[..3], [115, 163, 123]);
    }

    /// The light that water throws on the walls of Nuke: 60 pictures in a texture of 8 by 8.
    #[test]
    fn an_animation_shows_one_of_its_pictures() {
        let ripples = |on: i32, frame: f32| {
            material(
                "csgo_static_overlay.vfx",
                json!({
                    "IntParams": { "F_TEXTURE_ANIMATION": on, "g_nNumAnimationCells": 3 },
                    "FloatParams": { "g_flAnimationFrame": frame },
                    "VectorParams": { "g_vAnimationGrid": [2.0, 2.0, 0.0, 0.0] },
                    "TextureParams": { "g_tColor": "c" },
                }),
            )
        };
        let read = |_: &str| {
            let rows = [[1, 2, 3, 4], [5, 6, 7, 8]];
            Some(Pixels {
                width: 4,
                height: 2,
                rgba: rows.as_flattened().iter().flat_map(|&v| [v; 4]).collect(),
            })
        };
        // The fourth place of the grid is empty, so the last picture is the third.
        for (frame, expected) in [(0.0, [1, 2]), (1.0, [3, 4]), (9.0, [5, 6])] {
            let surface = surface_of(&ripples(1, frame), MaterialAlpha::Blend);
            assert_eq!(surface.tint, Tint::Whole);
            let bake = surface.base.unwrap();
            assert_eq!(bake.enlargement(), 2);
            let made = &bake.run(read)[0];
            assert_eq!((made.width, made.height), (2, 1));
            assert_eq!([made.rgba[0], made.rgba[4]], expected);
        }
        let still = surface_of(&ripples(0, 0.0), MaterialAlpha::Blend);
        assert_eq!(still, Surface::default());
    }

    /// Inferno's potted plants: the tint is for the flowers and not for the leaves.
    #[test]
    fn a_plant_is_tinted_where_its_mask_says() {
        let mut plant = material(
            "csgo_foliage.vfx",
            json!({ "TextureParams": { "g_tColor": "c", "g_tTintMask": "m" } }),
        );
        let factor = json!({ "baseColorFactor": [1.0, 0.0, 0.0, 1.0] });
        assert_eq!(surface_of(&plant, MaterialAlpha::Mask), Surface::default());
        plant["pbrMetallicRoughness"] = factor;
        for (mask, expected) in [(0, [200, 200, 200, 90]), (255, [200, 0, 0, 90])] {
            let read = |path: &str| match path {
                "c" => one_pixel([200, 200, 200, 90]),
                _ => one_pixel([mask, 7, 7, 7]),
            };
            // Its alpha says where the leaves are, so the tint goes into the texture.
            let surface = surface_of(&plant, MaterialAlpha::Mask);
            assert_eq!(surface.tint, Tint::Baked);
            assert_eq!(surface.base.unwrap().run(read)[0].rgba, expected);
            let surface = surface_of(&plant, MaterialAlpha::Opaque);
            assert_eq!(surface.tint, Tint::Masked([1.0, 0.0, 0.0]));
            let made = surface.base.unwrap().run(read);
            assert_eq!(made[0].rgba, [200, 200, 200, mask]);
        }
        plant["extras"]["vmat"]["TextureParams"]["g_tTintMask"] =
            json!("materials/default/default_mask.vtex");
        assert_eq!(surface_of(&plant, MaterialAlpha::Mask), Surface::default());
    }

    #[test]
    fn alpha_mode_and_cutoff_are_read_from_the_material() {
        let read = |v| alpha_of(&v);
        assert_eq!(read(json!({})), (MaterialAlpha::Opaque, 0.5));
        assert_eq!(
            read(json!({"alphaMode": "MASK", "alphaCutoff": 0.25})),
            (MaterialAlpha::Mask, 0.25)
        );
        assert_eq!(read(json!({"alphaMode": "BLEND"})).0, MaterialAlpha::Blend);
    }

    #[test]
    fn overlays_say_how_they_go_over_what_is_below() {
        for (shader, ints, expected) in [
            (OVERLAY, json!({}), MaterialAlpha::Opaque),
            (OVERLAY, json!({ "F_BLEND_MODE": 1 }), MaterialAlpha::Blend),
            (OVERLAY, json!({ "F_BLEND_MODE": 2 }), MaterialAlpha::Mask),
            (
                OVERLAY,
                json!({ "F_BLEND_MODE": 3 }),
                MaterialAlpha::Modulate,
            ),
            (OVERLAY, json!({ "F_BLEND_MODE": 4 }), MaterialAlpha::Add),
            (WATER, json!({}), MaterialAlpha::Blend),
            (
                "csgo_complex.vfx",
                json!({ "F_ADDITIVE_BLEND": 1 }),
                MaterialAlpha::Add,
            ),
            (ENVIRONMENT, json!({}), MaterialAlpha::Opaque),
        ] {
            let floats = json!({ "g_flAlphaTestReference": 0.3 });
            let made = material(shader, json!({ "IntParams": ints, "FloatParams": floats }));
            let (alpha, cutoff) = alpha_of(&made);
            assert_eq!(alpha, expected, "{shader} {ints}");
            if alpha == MaterialAlpha::Mask {
                assert!((cutoff - 0.3).abs() < 1e-6);
            }
        }
    }

    /// Ancient's pools: dark, as little light comes back from below.
    #[test]
    fn water_is_dark_and_more_of_it_shows_the_more_clouded_it_is() {
        let pool = |strength: f32, decay: f32| {
            let pool = material(
                WATER,
                json!({
                    "FloatParams": {
                        "g_flWaterFogStrength": strength,
                        "g_flWaterDecayStrength": decay,
                    },
                    "VectorParams": {
                        "g_vWaterFogColor": [0.5922, 0.4902, 0.349, 0.0],
                        "g_vWaterDecayColor": [0.3804, 0.502, 0.2314, 0.0],
                    },
                }),
            );
            water_color(&pool).unwrap()
        };
        let [r, g, b, a] = pool(0.7, 8.0);
        assert!(r.max(g).max(b) < 0.1 && a > 0.8, "{r} {g} {b} {a}");
        // Mud is brown; clear water lets what is below through.
        let mud = pool(20.0, 0.5);
        assert!(
            mud[0] > mud[1] && mud[1] > mud[2] && mud[0] > r * 2.0,
            "{mud:?}"
        );
        assert_eq!(pool(0.0, 0.0)[3], 0.5);
        assert_eq!(pool(80.0, 8.0)[3], 0.97);
        assert_eq!(water_color(&material(OVERLAY, json!({}))), None);
    }

    /// The concrete of Nuke has its roughness beside the normal. As a third part of the normal it
    /// made the walls blotchy.
    #[test]
    fn a_normal_of_two_channels_has_its_roughness_beside_it_or_elsewhere() {
        let mut wall = material(
            "csgo_complex.vfx",
            json!({
                "FloatParams": { "g_flMetalness": 0.2 },
                "TextureParams": { "g_tNormal": "n", "g_tAnisoGloss": "g" },
            }),
        );
        let made = |wall: &serde_json::Value, blue: u8| {
            let relief = surface_of(wall, MaterialAlpha::Opaque).relief.unwrap();
            let made = relief.run(|path| match path {
                "n" => one_pixel([128, 128, blue, 255]),
                "g" => one_pixel([90, 91, 0, 255]),
                _ => one_pixel([240, 1, 2, 3]),
            });
            assert_eq!(made[0].rgba[..2], [128, 128]);
            [made[0].rgba[2], made[0].rgba[3]]
        };
        assert_eq!(made(&wall, 74), [74, 51]);
        assert_eq!(made(&wall, 0), [90, 51]);
        let textures = &mut wall["extras"]["vmat"]["TextureParams"];
        textures["g_tAnisoGloss"] = json!("materials/default/gloss");
        textures["g_tMetalness"] = json!("m");
        assert_eq!(made(&wall, 0), [PLAIN_ROUGHNESS, 240]);
        wall["extras"]["vmat"]["TextureParams"]["g_tNormal"] = json!("materials/default/normal");
        assert_eq!(surface_of(&wall, MaterialAlpha::Opaque).relief, None);
    }

    #[test]
    fn dust_covers_what_is_behind_glass_and_clean_glass_is_a_film() {
        let clean = material(
            GLASS,
            json!({ "TextureParams": {
                "g_tGlassDust": "materials/default/dust",
            }}),
        );
        assert_eq!(surface_of(&clean, MaterialAlpha::Blend).base, None);
        let window = material(
            GLASS,
            json!({
                "VectorParams": { "g_flTranslucencyRemap": [0.0, 0.8] },
                "TextureParams": { "g_tGlassDust": "dust", "g_tGlassTintColor": "tint" },
            }),
        );
        let made = |dust: [u8; 4], tint: [u8; 4]| {
            let bake = surface_of(&window, MaterialAlpha::Blend).base.unwrap();
            let made = bake.run(|path| one_pixel(if path == "dust" { dust } else { tint }));
            <[u8; 4]>::try_from(&made[0].rgba[..]).unwrap()
        };
        // Without dust it is the same film; with all of it 80 % of the rest is covered.
        let film = GLASS_COLOR;
        let [r, g, b] = [film[0], film[1], film[2]].map(srgb_byte);
        assert_eq!(made([9, 9, 9, 0], [255; 4]), [r, g, b, to_byte(film[3])]);
        let covered = made([9, 9, 9, 255], [255; 4])[3];
        assert_eq!(covered, to_byte(1.0 - (1.0 - film[3]) * 0.2));
        // Green glass is green and darkens.
        let [r, g, b, a] = made([9, 9, 9, 0], [0, 255, 0, 255]);
        assert!(g > r && g > b && a == 255);
        // Textures that can not be read leave a film too, not a white wall.
        let bake = surface_of(&window, MaterialAlpha::Blend).base.unwrap();
        assert_eq!(bake.run(|_| None)[0].rgba[3], to_byte(film[3]));
    }

    /// The windows of Cache were white, as only their front was drawn.
    #[test]
    fn a_window_shows_what_is_painted_behind_its_front() {
        let mut window = material(
            PANES,
            json!({ "TextureParams": {
                "g_tColor": "front", "g_tLayer0Mask": "mask", "g_tTintMask": "black",
                "g_tLayer1Color": "curtain", "g_tLayer2Color": "room",
            }}),
        );
        window["pbrMetallicRoughness"] = json!({ "baseColorFactor": [0.2, 0.2, 0.2, 1.0] });
        let surface = surface_of(&window, MaterialAlpha::Opaque);
        assert_eq!(surface.tint, Tint::Baked);
        let made = |mask: u8, curtain: u8| {
            let read = |path: &str| match path {
                "front" => one_pixel([240, 240, 240, 255]),
                "mask" => one_pixel([mask, 0, 0, 255]),
                "curtain" => one_pixel([100, 0, 0, curtain]),
                "room" => one_pixel([0, 0, 50, 255]),
                _ => one_pixel([0, 0, 0, 255]),
            };
            let made = surface.base.as_ref().unwrap().run(read);
            [made[0].rgba[0], made[0].rgba[1], made[0].rgba[2]]
        };
        assert_eq!(made(255, 0), [240; 3], "the mask of the tint is black");
        assert_eq!(made(0, 255), [100, 0, 0]);
        assert_eq!(made(0, 0), [0, 0, 50]);
    }

    #[test]
    fn what_glows_is_brighter_than_its_colour() {
        let sign = |through: f32, brightness: f32| {
            let sign = material(
                "csgo_complex.vfx",
                json!({
                    "IntParams": { "F_SELF_ILLUM": 1 },
                    "FloatParams": {
                        "g_flSelfIllumAlbedoFactor": through,
                        "g_flSelfIllumBrightness": brightness,
                    },
                    "TextureParams": { "g_tColor": "c", "g_tSelfIllumMask": "glow" },
                }),
            );
            let bake = surface_of(&sign, MaterialAlpha::Opaque).base.unwrap();
            let made = bake.run(|path| match path {
                "c" => one_pixel([0, 100, 100, 7]),
                _ => one_pixel([200, 0, 100, 255]),
            });
            <[u8; 4]>::try_from(&made[0].rgba[..]).unwrap()
        };
        // Its own colour lets nothing of the red through, or does not matter.
        assert_eq!(sign(1.0, 0.0)[..2], [0, 100]);
        assert_eq!(sign(0.0, 0.0)[..2], [200, 100]);
        let bright = sign(0.0, 4.0);
        assert!(
            bright[0] == 255 && bright[1] < 100 && bright[3] == 7,
            "{bright:?}"
        );
    }

    #[test]
    fn mirage_keeps_its_first_layer_and_gets_the_second() {
        let plaster = |layers: i32| {
            material(
                LIGHTMAPPED,
                json!({
                    "IntParams": { "F_LAYERS": layers },
                    "TextureParams": {
                        "g_tColor": "a", "g_tLayer2Color": "b", "g_tBlendModulation": "m",
                    },
                }),
            )
        };
        let surface = surface_of(&plaster(1), MaterialAlpha::Opaque);
        let read = |path: &str| match path {
            "a" => one_pixel([10, 20, 30, 40]),
            "b" => one_pixel([50, 60, 70, 80]),
            _ => one_pixel([29, 179, 0, 254]),
        };
        assert_eq!(surface.base.unwrap().run(read)[0].rgba, [10, 20, 30, 179]);
        assert_eq!(
            surface.second.unwrap().0.run(read)[0].rgba,
            [50, 60, 70, 179]
        );
        assert_eq!(
            surface_of(&plaster(0), MaterialAlpha::Opaque),
            Surface::default()
        );
    }

    #[test]
    fn the_second_layer_is_placed_from_the_coordinates_of_the_first() {
        let uv = uv_after([2.0, 4.0, 0.5, 0.0], [1.0, 1.0, 0.25, 0.75]);
        // u = 0.3 is 1.1 on the first layer and 0.55 on the second.
        assert!((1.1 * uv[0] + uv[2] - 0.55).abs() < 1e-6);
        assert!((0.3 * 4.0 * uv[1] + uv[3] - 1.05).abs() < 1e-6);
    }
}
