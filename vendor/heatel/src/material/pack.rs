//! Images made from a texture's pixels rather than the texture itself.

/// An image made from a texture's pixels instead of the texture itself, as Source2Viewer 20
/// wrote the materials' inputs: it unpacked each channel a glTF slot wants into an image of
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Pack {
    /// One channel (0 red .. 3 alpha) as a grey image.
    Channel(u8),
    /// Occlusion/roughness/metallic of a `g_tMasks1`: no occlusion (red 255), fully rough
    /// (green 255), metallic as the blue channel, opaque. Written to [`orm_uri`] of the
    /// masks' file name.
    Orm,
    /// The same image from a texture that holds the metalness in this channel (0 red ..
    /// 3 alpha), as CS2's `g_tMetalness` does.
    Metalness(u8),
    /// The same with the roughness too, in the first channel, and the metalness in the second:
    /// a weapon's `g_tMetalness`.
    RoughnessMetalness(u8, u8),
    /// The colour channels, opaque.
    Rgb,
    /// The normal that CS2 keeps in the red and green channels, as a point on half an
    /// octahedron, as a plain one. The blue channel is not part of it: it may be the roughness.
    HalfOctahedronNormal,
}

impl Pack {
    /// Rewrites RGBA8 pixels of the texture into the packed image.
    pub fn apply(self, rgba8: &mut [u8]) {
        for px in rgba8.as_chunks_mut::<4>().0 {
            match self {
                Self::Channel(c) => {
                    let v = px[usize::from(c & 3)];
                    *px = [v, v, v, 255];
                }
                Self::Orm => *px = [255, 255, px[2], 255],
                Self::Metalness(c) => *px = [255, 255, px[usize::from(c & 3)], 255],
                Self::RoughnessMetalness(r, m) => {
                    *px = [255, px[usize::from(r & 3)], px[usize::from(m & 3)], 255];
                }
                Self::Rgb => px[3] = 255,
                Self::HalfOctahedronNormal => {
                    let n = half_octahedron_normal([px[0], px[1]]);
                    let [x, y, z] = n.map(|v| ((v * 0.5 + 0.5) * 255.0).round() as u8);
                    *px = [x, y, z, 255];
                }
            }
        }
    }
}

/// The unit vector stored as a point on half an octahedron, whose middle is 128, 128.
pub fn half_octahedron_normal(packed: [u8; 2]) -> [f32; 3] {
    let [a, b] = packed.map(|v| f32::from(v) / 255.0);
    let (x, y) = (a + b - 256.0 / 255.0, a - b);
    let z = 1.0 - x.abs() - y.abs();
    let length = (x * x + y * y + z * z).sqrt().max(1e-6);
    [x / length, y / length, z / length]
}

/// The file name of the occlusion/roughness/metallic image made from the masks written as
/// `masks_uri` (`x.png` becomes `x_orm.png`).
pub fn orm_uri(masks_uri: &str) -> String {
    match masks_uri.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}_orm.{ext}"),
        None => format!("{masks_uri}_orm"),
    }
}
