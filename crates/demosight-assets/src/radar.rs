//! The floors of a map's radar. Maps with rooms above each other (de_nuke, de_train, de_vertigo)
//! have one radar picture for each floor, and the overview file says at which height one ends.

use crate::Vfs;
use crate::resource::RadarData;

/// One floor of the radar: its picture and the heights it is for, `min_z` included.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RadarFloor {
    /// As the overview file calls it: `default` or `lower`.
    pub name: String,
    pub min_z: f32,
    pub max_z: f32,
    pub image: RadarData,
}

/// The floors of `map` from the highest down; empty when the map has a single radar picture.
/// `radar` is that map's main picture, whose place and scale the other floors share.
pub fn load_radar_floors(vfs: &Vfs, map: &str, radar: &RadarData) -> Vec<RadarFloor> {
    let Ok(text) = vfs.read(&format!("resource/overviews/{map}.txt")) else {
        return Vec::new();
    };
    let floors: Vec<RadarFloor> = vertical_sections(&String::from_utf8_lossy(&text))
        .into_iter()
        .filter_map(|(name, min_z, max_z)| {
            let image = if name.eq_ignore_ascii_case("default") {
                radar.clone()
            } else {
                let path = format!("panorama/images/overheadmaps/{map}_{name}_radar_psd.vtex_c");
                let texture = heatel::Texture::parse(&vfs.read(&path).ok()?).ok()?;
                RadarData {
                    width: texture.width(),
                    height: texture.height(),
                    rgba: texture.to_rgba8().ok()?,
                    ..radar.clone()
                }
            };
            Some(RadarFloor {
                name,
                min_z,
                max_z,
                image,
            })
        })
        .collect();
    if floors.len() < 2 {
        return Vec::new();
    }
    floors
}

/// Which floor a height belongs to, the nearest one when it is outside all of them.
pub fn radar_floor_at(floors: &[RadarFloor], z: f32) -> usize {
    let away = |f: &RadarFloor| (f.min_z - z).max(z - f.max_z).max(0.0);
    floors
        .iter()
        .position(|f| (f.min_z..f.max_z).contains(&z))
        .or_else(|| {
            (0..floors.len()).min_by(|&a, &b| away(&floors[a]).total_cmp(&away(&floors[b])))
        })
        .unwrap_or(0)
}

/// The `verticalsections` of an overview file as name, lowest and highest height, from the
/// highest down.
fn vertical_sections(text: &str) -> Vec<(String, f32, f32)> {
    let words = words(text);
    let mut at = match words
        .iter()
        .position(|w| w.eq_ignore_ascii_case("verticalsections"))
    {
        Some(at) if words.get(at + 1).is_some_and(|w| w == "{") => at + 2,
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    while let Some(name) = words.get(at).filter(|w| *w != "}") {
        if words.get(at + 1).is_none_or(|w| w != "{") {
            return Vec::new();
        }
        at += 2;
        let (mut min_z, mut max_z) = (None, None);
        while let Some(key) = words.get(at).filter(|w| *w != "}") {
            let value = words.get(at + 1).and_then(|v| v.parse::<f32>().ok());
            if key.eq_ignore_ascii_case("AltitudeMin") {
                min_z = value;
            } else if key.eq_ignore_ascii_case("AltitudeMax") {
                max_z = value;
            }
            at += 2;
        }
        at += 1;
        if let (Some(min_z), Some(max_z)) = (min_z, max_z)
            && min_z < max_z
        {
            out.push((name.clone(), min_z, max_z));
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// The quoted words and braces of a key-value text, without its comments.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        while let Some(at) = rest.find(['"', '{', '}', '/']) {
            let (mark, after) = rest[at..].split_at(1);
            match mark {
                "\"" => {
                    let Some(end) = after.find('"') else { break };
                    out.push(after[..end].to_string());
                    rest = &after[end + 1..];
                }
                "/" if after.starts_with('/') => break,
                "/" => rest = after,
                brace => {
                    out.push(brace.to_string());
                    rest = after;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUKE: &str = r#"// HLTV overview description file for de_nuke.bsp

"de_nuke"
{
	"material"	"overviews/de_nuke"	// texture file
	"pos_x"		"-3453"	// upper left world coordinate
	"scale"		"7"

	"verticalsections"
	{
		"default" // use the primary radar image
		{
			"AltitudeMax" "10000"
			"AltitudeMin" "-495"
		}
		"lower" // i.e. de_nuke_lower_radar.dds
		{
			"AltitudeMax" "-495"
			"AltitudeMin" "-10000"
		}
	}
	"CTSpawn_x"	"0.82"
}
"#;

    #[test]
    fn floors_come_from_the_overview_file_highest_first() {
        assert_eq!(
            vertical_sections(NUKE),
            [
                ("default".to_string(), -495.0, 10000.0),
                ("lower".to_string(), -10000.0, -495.0),
            ]
        );
        assert!(vertical_sections("\"de_mirage\" { \"scale\" \"5.00\" }").is_empty());
        assert!(vertical_sections("\"verticalsections\" \"no\"").is_empty());
        assert!(vertical_sections("\"verticalsections\" { \"default\"").is_empty());
    }

    #[test]
    fn a_height_belongs_to_the_floor_around_it_or_the_nearest() {
        let floor = |name: &str, min_z, max_z| RadarFloor {
            name: name.into(),
            min_z,
            max_z,
            image: RadarData {
                map: "de_nuke".into(),
                width: 0,
                height: 0,
                rgba: Vec::new(),
                pos_x: 0.0,
                pos_y: 0.0,
                scale: 7.0,
                rotate: 0.0,
                zoom: 1.0,
                material: String::new(),
            },
        };
        let floors = [
            floor("default", -495.0, 10000.0),
            floor("lower", -10000.0, -495.0),
        ];
        for (z, want) in [
            (0.0, 0),
            (-495.0, 0),
            (-496.0, 1),
            (20000.0, 0),
            (-20000.0, 1),
        ] {
            assert_eq!(radar_floor_at(&floors, z), want, "{z}");
        }
        assert_eq!(radar_floor_at(&[], 0.0), 0);
    }
}
