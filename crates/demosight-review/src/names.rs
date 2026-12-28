//! Names shown to the user for weapons, maps and places. Raw demo names never reach the screen.

/// How a weapon is written on screen. Names this build does not know are shown as they are.
pub fn weapon_label(raw: &str) -> &str {
    let name = raw.strip_prefix("weapon_").unwrap_or(raw);
    match name {
        "ak47" => "AK-47",
        "m4a1" | "m4a4" => "M4A4",
        "m4a1_silencer" | "m4a1_silencer_off" => "M4A1-S",
        "usp_silencer" | "usp_silencer_off" => "USP-S",
        "hkp2000" | "p2000" => "P2000",
        "glock" => "Glock-18",
        "deagle" => "沙漠之鹰",
        "revolver" => "R8",
        "awp" => "AWP",
        "ssg08" => "SSG 08",
        "scar20" => "SCAR-20",
        "g3sg1" => "G3SG1",
        "galilar" => "Galil AR",
        "famas" => "FAMAS",
        "aug" => "AUG",
        "sg556" | "sg553" => "SG 553",
        "mp9" => "MP9",
        "mp7" => "MP7",
        "mp5sd" => "MP5-SD",
        "mac10" => "MAC-10",
        "ump45" => "UMP-45",
        "p90" => "P90",
        "bizon" => "野牛",
        "fiveseven" => "FN57",
        "tec9" => "Tec-9",
        "cz75a" => "CZ75",
        "p250" => "P250",
        "elite" => "双持贝瑞塔",
        "nova" => "Nova",
        "xm1014" => "XM1014",
        "sawedoff" => "截短霰弹枪",
        "mag7" => "MAG-7",
        "m249" => "M249",
        "negev" => "Negev",
        "taser" => "电击枪",
        "hegrenade" => "手雷",
        "flashbang" => "闪光弹",
        "smokegrenade" => "烟雾弹",
        "molotov" => "燃烧瓶",
        "incgrenade" | "incendiary" => "燃烧弹",
        "decoy" => "诱饵弹",
        "inferno" => "火",
        "c4" | "planted_c4" => "C4",
        "world" | "worldspawn" => "坠落",
        "bayonet" => "刺刀",
        "knife_css" => "海豹短刀",
        "knife_flip" => "折叠刀",
        "knife_gut" => "穿肠刀",
        "knife_karambit" => "爪子刀",
        "knife_m9_bayonet" => "M9 刺刀",
        "knife_tactical" => "猎杀者匕首",
        "knife_falchion" => "弯刀",
        "knife_survival_bowie" => "鲍伊猎刀",
        "knife_butterfly" => "蝴蝶刀",
        "knife_push" => "暗影双匕",
        "knife_cord" => "系绳匕首",
        "knife_canis" => "求生匕首",
        "knife_ursus" => "熊刀",
        "knife_gypsy_jackknife" => "折刀",
        "knife_outdoor" => "流浪者匕首",
        "knife_stiletto" => "短剑",
        "knife_widowmaker" => "锯齿爪刀",
        "knife_skeleton" => "骷髅匕首",
        "knife_kukri" => "廓尔喀刀",
        "knife" | "knife_t" | "knife_ct" | "knifegg" | "knife_ghost" => "刀",
        _ if name.starts_with("knife") => "刀",
        _ => name,
    }
}

/// `de_mirage` is shown as `Mirage`.
pub fn map_label(raw: &str) -> String {
    let name = raw.rsplit('/').next().unwrap_or(raw);
    let name = ["de_", "cs_", "ar_", "workshop_"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name);
    match name {
        "dust2" => return "Dust II".to_string(),
        "" => return "未知地图".to_string(),
        _ => {}
    }
    name.split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut letters = word.chars();
            match letters.next() {
                Some(first) => first.to_uppercase().chain(letters).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Names the game gives to parts of its maps. `None` when there is no Chinese name for one yet.
pub fn place_label(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "CTSpawn" => "CT 出生点",
        "TSpawn" => "T 出生点",
        "BombsiteA" => "A 点",
        "BombsiteB" => "B 点",
        "Middle" | "Mid" => "中路",
        "TopofMid" => "中路上方",
        "MidDoors" => "中门",
        "PalaceInterior" => "宫殿",
        "PalaceAlley" => "宫殿外巷",
        "Catwalk" | "ShortStairs" => "小道",
        "Apartments" => "B 公寓",
        "Connector" => "连接",
        "Underpass" => "下水道",
        "Jungle" => "丛林",
        "SideAlley" => "侧巷",
        "BackAlley" => "后巷",
        "Shop" => "市场",
        "Stairs" => "楼梯",
        "SnipersNest" => "狙击窗",
        "House" => "房间",
        "Truck" => "B 点车旁",
        "TRamp" | "ARamp" => "A 坡道",
        "Ladder" => "梯子",
        "Scaffolding" => "脚手架",
        "Banana" => "香蕉道",
        "Library" => "书房",
        "Pit" => "大坑",
        "Balcony" => "阳台",
        "Kitchen" => "厨房",
        "Quad" => "四箱",
        "Arch" => "拱门",
        "Ruins" => "废墟",
        "LongA" => "A 大道",
        "LongDoors" => "A 大门",
        "UpperTunnel" => "上隧道",
        "LowerTunnel" => "下隧道",
        "ExtendedA" => "A 平台",
        "OutsideLong" => "A 大道外",
        "UnderA" => "A 点下方",
        "BDoors" => "B 门",
        "Hole" => "B 洞",
        "Outside" => "外场",
        "Lobby" => "大厅",
        "Ramp" => "坡道",
        "Hut" => "小屋",
        "Secret" => "密道",
        "Heaven" => "天堂",
        "Hell" => "地狱",
        "Vents" => "通风管",
        "Tunnels" | "Tunnel" => "隧道",
        "Garage" => "车库",
        "Control" => "控制室",
        "Main" => "主道",
        "Water" => "水下",
        "Bridge" => "桥",
        "Canal" => "水道",
        "Construction" => "工地",
        "Street" => "街道",
        "Walkway" => "走道",
        "Alley" => "小巷",
        "Cave" => "洞穴",
        "Window" => "窗口",
        "Courtyard" => "庭院",
        "Restroom" | "Bathroom" => "洗手间",
        "Donut" => "甜甜圈",
        "Elbow" => "拐角",
        "Fountain" => "喷泉",
        "Playground" => "游乐场",
        "Monster" => "怪物道",
        "Toilets" => "厕所",
        "Short" => "短道",
        "Long" => "长道",
        // Missing across local demos (Dust II, Anubis, Inferno)
        "TunnelStairs" => "隧道楼梯",
        "OutsideTunnel" => "隧道外",
        "Side" => "侧道",
        "BackofB" => "B 点后方",
        "Bricks" => "砖墙",
        "CTSideUpper" => "CT 上层",
        "TSideUpper" => "T 上层",
        "TStairs" => "T 楼梯",
        "Deck" => "甲板",
        "LowerMid" => "下中路",
        "SecondMid" | "AltMid" => "二中路",
        "Upstairs" => "楼上",
        // Common callouts across other competitive maps
        "TicketBooth" => "售票亭",
        "Graveyard" => "墓地",
        "Boiler" => "锅炉房",
        "Speedway" => "高速路",
        "Porch" => "门廊",
        "Backyard" => "后院",
        "Garden" => "花园",
        "Palace" => "宫殿",
        "Pillar" | "Pillars" => "柱子",
        "Plateau" => "高台",
        "Boat" => "小船",
        "Rug" | "Rugs" => "地毯",
        "Temple" => "神庙",
        "DoubleDoors" => "双门",
        "Radio" => "无线电房",
        "Trophy" => "奖杯室",
        "Squeaky" => "铁门",
        "Rafters" => "二楼栏杆",
        "Silo" => "油桶",
        "Decon" => "净化室",
        "Mini" => "小门",
        "Toxic" => "毒屋",
        "Party" => "派对区",
        "Park" => "公园",
        "Bank" => "银行",
        "Dumpster" => "垃圾箱",
        "Sewers" => "下水道",
        "Elevator" => "电梯",
        "Crane" => "吊车",
        "Generator" => "发电机",
        "Ivy" => "常春藤",
        "Popdog" => "梯子间",
        "Checkers" => "棋盘格",
        "Forklift" => "叉车",
        "Highway" => "高架桥",
        "Sunroom" => "阳光房",
        "Warehouse" => "仓库",
        // Missing across Nuke pro demos
        "Admin" => "管理室",
        "Vending" => "售货机",
        "Roof" => "屋顶",
        "HutRoof" => "小屋顶",
        "LockerRoom" => "更衣室",
        "Observation" => "观察室",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weapons_have_one_name_however_the_demo_spells_them() {
        assert_eq!(weapon_label("weapon_ak47"), "AK-47");
        assert_eq!(weapon_label("ak47"), "AK-47");
        assert_eq!(weapon_label("m4a1_silencer"), "M4A1-S");
        assert_eq!(weapon_label("knife"), "刀");
        assert_eq!(weapon_label("knife_t"), "刀");
        assert_eq!(weapon_label("knife_stiletto"), "短剑");
        assert_eq!(weapon_label("bayonet"), "刺刀");
        assert_eq!(weapon_label("knife_karambit"), "爪子刀");
        assert_eq!(weapon_label("knife_butterfly"), "蝴蝶刀");
        assert_eq!(weapon_label("something_new"), "something_new");
    }

    #[test]
    fn maps_are_written_without_their_prefix() {
        assert_eq!(map_label("de_mirage"), "Mirage");
        assert_eq!(map_label("de_dust2"), "Dust II");
        assert_eq!(map_label("workshop/123/de_cache"), "Cache");
        assert_eq!(map_label(""), "未知地图");
    }

    #[test]
    fn places_from_local_demos_have_chinese_names() {
        for (raw, expected) in [
            ("TunnelStairs", "隧道楼梯"),
            ("OutsideTunnel", "隧道外"),
            ("Side", "侧道"),
            ("BackofB", "B 点后方"),
            ("Bricks", "砖墙"),
            ("CTSideUpper", "CT 上层"),
            ("TSideUpper", "T 上层"),
            ("TStairs", "T 楼梯"),
            ("Deck", "甲板"),
            ("LowerMid", "下中路"),
            ("SecondMid", "二中路"),
            ("Upstairs", "楼上"),
            ("Admin", "管理室"),
            ("Vending", "售货机"),
            ("Roof", "屋顶"),
            ("HutRoof", "小屋顶"),
            ("LockerRoom", "更衣室"),
            ("Observation", "观察室"),
        ] {
            assert_eq!(place_label(raw), Some(expected), "{raw}");
        }
    }
}
