//! Offline clans (`docs/formats.md`, "Clans"). The retail server owns clans; offline the profile
//! holds one: a name, an emblem and background from `system/claniconinfo.xml`, clan points, a
//! win/loss tally and named bot members. Rival clans are generated from the retail emblem set.
//! The menu's CLAN page creates, renames, edits and leaves the clan; the "Clan war" mode (retail
//! game type 22, a clan scrim) plays it against a rival: elimination rounds, emblems and clan
//! names on the HUD header, kill feed and scoreboard, clan points settled when the match ends.

use crate::{
    game::{Player, Reward, Team},
    level::Level,
    menu::{Mode, Page, State},
    mrs::{Vfs, bad, xml},
    phase::{MatchStart, MatchSystems, MenuSystems},
    profile::{MatchGain, Profile},
    session::{Clock, Rules},
    ui::{
        ACCENT, Cut, DIM, EDGE, INK, MUTE, ON_ACCENT, RAISED, Segs, TEXT, body, button, caption,
        compact, digits, display, mono, primary, section, segs, shadow, shape, strong, tracking,
    },
    view::decode,
};
use bevy::{
    image::ImageSampler,
    input::{ButtonState, keyboard::KeyboardInput},
    prelude::*,
    text::Justify,
    ui::{GlobalZIndex, UiTargetCamera},
};
use std::{collections::HashMap, io};

/// Longest clan name: `interface/default/clan.xml`, the create dialog's `ClanCreate_ClanName`
/// edit box (**observed** `MAXLENGTH` 12).
pub const NAME_MAX: usize = 12;
/// Shortest name (**inferred**; the data only says "the clan name is incorrect", cserror 30036).
pub const NAME_MIN: usize = 2;
/// Level and bounty to create a clan: `strings.xml` `UI_CLAN_12` (**observed**: "level 10 or
/// higher and 20,000 BT"; the older `cserror.xml` 30050 and a comment in `clan.xml` say 1000).
pub const CREATE_LEVEL: u32 = 10;
pub const CREATE_BOUNTY: u32 = 20_000;
/// Founding members besides the leader: the `clan.xml` comment on the create dialog (**observed**:
/// "an additional 4 founding members"). Offline the bots are the founders.
pub const FOUNDERS: usize = 4;
/// Most bot members a clan keeps (**inferred**).
pub const MAX_BOTS: usize = 11;
/// Members on a side of a clan war: `gametypecfg.xml` game type 22 has `MAXPLAYERS` 8 only
/// (**observed**), so 4 against 4; `clanwar.xml` has four user panels per side.
pub const WAR_SIZE: usize = 4;
/// Clan points of a new clan (**inferred**: tier 11 of `leaguetier.xml`, the middle of 0..2400).
pub const START_POINTS: u32 = 1000;
/// Rating difference a rival may have (**observed**: `league.xml` `rating_gap` 300, applied to
/// clans **inferred**).
pub const RATING_GAP: u32 = 300;
/// Elo scale (**inferred**: the chess standard; `league.xml` only names an `elo_define`).
const ELO_SCALE: f32 = 400.0;
/// Atlas cell size in pixels and cells per row (**inferred** from the images: `clanicon_00.png`
/// and `clanbg_00.png` are 1024 px wide with their pictures on a 100 px grid, `OFFSET` = cell).
const CELL: f32 = 100.0;
const COLUMNS: u32 = 10;
/// Retail `claniconinfo.xml` `SOURCE`s, loaded from `interface/loadable/` (the `interface/default`
/// copy of the emblem atlas holds one logo only). Prefixes only: older installs ship one atlas
/// each as `.png` (`clanicon_00.png`), newer Steam builds `.dds` and more than one emblem atlas
/// (`clanicon_01.dds`).
const ICON_SOURCE: &str = "clanicon_";
const BACK_SOURCE: &str = "clanbg_";
const ATLAS_EXTS: [&str; 2] = ["png", "dds"];

/// Handles of the rivals' members: four each for the 13 rivals (**inferred**: the data has no
/// names for players).
const RIVAL_HANDLES: [&str; 52] = [
    "Ash", "Bolt", "Cinder", "Dagger", "Ember", "Falcon", "Gale", "Havoc", "Iron", "Jinx", "Kite",
    "Lynx", "Moth", "Nova", "Onyx", "Pike", "Quill", "Raven", "Slate", "Thorn", "Umber", "Vex",
    "Wisp", "Xeno", "Yarrow", "Zephyr", "Rook", "Sable", "Talon", "Viper", "Wren", "Zinc", "Amber",
    "Blaze", "Cobalt", "Drift", "Echo", "Flint", "Granite", "Hawk", "Ivory", "Jade", "Knox",
    "Lark", "Mist", "Nyx", "Opal", "Pyre", "Quartz", "Ridge", "Shard", "Tundra",
];
/// Handles for the player's bot members, none shared with a rival (**inferred**); one more than
/// [`MAX_BOTS`] so the player's own name can be one of them.
const CLAN_HANDLES: [&str; 12] = [
    "Aegis", "Basalt", "Corvus", "Dune", "Flare", "Glint", "Harrier", "Indigo", "Jasper",
    "Kestrel", "Lotus", "Mirage",
];

/// One `<CLANICONINFO>`: `id` is the number of its `ICONID` (`C1000005` -> 1000005), `cell` its
/// `OFFSET` in the atlas `source` (its `SOURCE`, lower case).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u32,
    pub cell: u32,
    pub name: String,
    pub source: String,
}

/// The `VISIBLE` emblems and backgrounds of `claniconinfo.xml` (the file lists 100 + 20, 52 + 9 of
/// them visible), or their strings missing: `names` maps `CLAN_ICON_*` / `CLAN_BG_*` to text.
pub fn parse_icons(
    xml_text: &str,
    names: &HashMap<String, String>,
) -> io::Result<(Vec<Entry>, Vec<Entry>)> {
    let doc = xml(xml_text, "claniconinfo.xml")?;
    let (mut emblems, mut backs) = (Vec::new(), Vec::new());
    for n in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("CLANICONINFO"))
    {
        let get = |tag: &str| {
            n.children()
                .find(|c| c.has_tag_name(tag))
                .and_then(|c| c.text())
                .map(str::trim)
                .ok_or_else(|| bad(format!("claniconinfo.xml: <{tag}> missing")))
        };
        if get("VISIBLE")? != "TRUE" {
            continue;
        }
        let emblem = get("EMBLEM")? == "TRUE";
        let want = if emblem { ICON_SOURCE } else { BACK_SOURCE };
        let source = get("SOURCE")?.to_ascii_lowercase();
        let (stem, ext) = source.rsplit_once('.').unwrap_or((&source, ""));
        if !stem.starts_with(want) || !ATLAS_EXTS.contains(&ext) || stem.contains('/') {
            return Err(bad(format!(
                "claniconinfo.xml: unexpected SOURCE {}",
                get("SOURCE")?
            )));
        }
        let num = |s: &str| {
            s.parse()
                .map_err(|_| bad(format!("claniconinfo.xml: bad number {s:?}")))
        };
        let key = get("NAME")?.trim_start_matches("STR:");
        // newer Steam builds list visible entries whose text is not in strings.xml yet
        let Some(name) = names.get(key) else {
            warn!("claniconinfo.xml: {key} has no text in strings.xml, skipped");
            continue;
        };
        let entry = Entry {
            id: num(get("ICONID")?.trim_start_matches('C'))?,
            cell: num(get("OFFSET")?)?,
            name: name.clone(),
            source,
        };
        (if emblem { &mut emblems } else { &mut backs }).push(entry);
    }
    Ok((emblems, backs))
}

/// A generated rival clan. Its name and emblem are one retail emblem design (`REX(Gold)`: the clan
/// REX with the gold variant).
#[derive(Clone, Debug)]
pub struct Rival {
    pub name: String,
    pub emblem: u32,
    pub bg: u32,
    pub points: u32,
    pub members: Vec<String>,
}

/// Emblem atlases, the visible entries and the rivals built from them.
#[derive(Resource, Clone)]
pub struct ClanArt {
    /// Every atlas the entries name, by their lower-case `SOURCE`.
    atlases: HashMap<String, Handle<Image>>,
    pub emblems: Vec<Entry>,
    pub backgrounds: Vec<Entry>,
    pub rivals: Vec<Rival>,
}

impl ClanArt {
    pub fn load(vfs: &Vfs, images: &mut Assets<Image>) -> io::Result<Self> {
        let strings = vfs.read_text("system/strings.xml")?;
        let strings = xml(&strings, "system/strings.xml")?;
        let names: HashMap<String, String> = strings
            .descendants()
            .filter(|n| n.has_tag_name("STR"))
            .filter_map(|n| Some((n.attribute("id")?.to_owned(), n.text()?.to_owned())))
            .filter(|(k, _)| k.starts_with("CLAN_ICON_") || k.starts_with("CLAN_BG_"))
            .collect();
        let (emblems, backgrounds) =
            parse_icons(&vfs.read_text("system/claniconinfo.xml")?, &names)?;
        let mut atlases = HashMap::new();
        for source in emblems.iter().chain(&backgrounds).map(|e| &e.source) {
            if atlases.contains_key(source) {
                continue;
            }
            let path = format!("interface/loadable/{source}");
            let image = decode(&vfs.read(&path)?, "png", true, ImageSampler::linear())
                .ok_or_else(|| bad(format!("{path}: cannot decode")))?;
            atlases.insert(source.clone(), images.add(image));
        }
        let rivals = rivals(&emblems, &backgrounds);
        Ok(Self {
            atlases,
            emblems,
            backgrounds,
            rivals,
        })
    }

    fn rect(cell: u32) -> Rect {
        let (x, y) = (
            (cell % COLUMNS) as f32 * CELL,
            (cell / COLUMNS) as f32 * CELL,
        );
        Rect::new(x, y, x + CELL, y + CELL)
    }

    /// The entry `id` of `list` (its first one when `id` is unknown) as a cut of its atlas.
    fn node(&self, list: &[Entry], id: u32) -> ImageNode {
        let Some(e) = list.iter().find(|e| e.id == id).or(list.first()) else {
            return ImageNode::default();
        };
        ImageNode {
            rect: Some(Self::rect(e.cell)),
            ..ImageNode::new(self.atlases.get(&e.source).cloned().unwrap_or_default())
        }
    }

    pub fn icon(&self, id: u32) -> ImageNode {
        self.node(&self.emblems, id)
    }

    pub fn back(&self, id: u32) -> ImageNode {
        self.node(&self.backgrounds, id)
    }
}

/// The retail emblem designs as rival clans: the design name before the colour, the colour
/// variant and background by position, points 700..=1300 in steps of 50 and four handles each
/// (all **inferred**; the data has no clans).
pub fn rivals(emblems: &[Entry], backs: &[Entry]) -> Vec<Rival> {
    let split = |e: &Entry| {
        let (design, colour) = e.name.split_once('(').unwrap_or((&e.name, ""));
        (
            design.trim().to_owned(),
            colour.trim_end_matches(')').to_owned(),
        )
    };
    let mut designs: Vec<String> = Vec::new();
    for e in emblems {
        let d = split(e).0;
        if !designs.contains(&d) {
            designs.push(d);
        }
    }
    designs
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let of: Vec<&Entry> = emblems.iter().filter(|e| split(e).0 == name).collect();
            Rival {
                emblem: of[i % of.len()].id,
                bg: backs.get(i % backs.len().max(1)).map_or(0, |b| b.id),
                points: 700 + 50 * i as u32,
                members: (0..WAR_SIZE)
                    .map(|j| RIVAL_HANDLES[(i * WAR_SIZE + j) % RIVAL_HANDLES.len()].to_owned())
                    .collect(),
                name,
            }
        })
        .collect()
}

/// The rival for the next war: among those within [`RATING_GAP`] of `points` the one `games`
/// selects in turn (so wars rotate), else the closest.
pub fn pick_rival(rivals: &[Rival], points: u32, games: u32) -> &Rival {
    let near: Vec<&Rival> = rivals
        .iter()
        .filter(|r| r.points.abs_diff(points) <= RATING_GAP)
        .collect();
    match near.len() {
        0 => rivals
            .iter()
            .min_by_key(|r| r.points.abs_diff(points))
            .expect("rivals"),
        n => near[games as usize % n],
    }
}

/// Elo K factor by games played: `leaguekfactorsetting.xml` (**observed**: 50 from 0 games, 30
/// from 11, 20 from 51; use for clans **inferred**).
fn k_factor(games: u32) -> f32 {
    match games {
        0..=10 => 50.0,
        11..=50 => 30.0,
        _ => 20.0,
    }
}

/// A character of a clan name: letters, digits, space, `-` and `_` (**inferred**).
fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_')
}

/// A name the create dialog takes: [`NAME_MIN`]..=[`NAME_MAX`] name characters, not starting or
/// ending with a space.
pub fn name_ok(name: &str) -> bool {
    (NAME_MIN..=NAME_MAX).contains(&name.chars().count())
        && name.trim() == name
        && name.chars().all(name_char)
}

/// The player's clan, saved in the profile as `clan=NAME|EMBLEM|BG|POINTS|WINS|LOSSES|a,b,c`.
#[derive(Clone, Debug, PartialEq)]
pub struct Clan {
    pub name: String,
    /// `ICONID` numbers of the emblem and the background.
    pub emblem: u32,
    pub bg: u32,
    pub points: u32,
    pub wins: u32,
    pub losses: u32,
    /// Bot members; the first is the officer, the player is the leader.
    pub members: Vec<String>,
}

impl Clan {
    pub fn to_text(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.name,
            self.emblem,
            self.bg,
            self.points,
            self.wins,
            self.losses,
            self.members.join(",")
        )
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let f: Vec<&str> = text.trim().split('|').collect();
        let [name, emblem, bg, points, wins, losses, members] = f[..] else {
            return Err(format!("clan: need 7 fields, got {}", f.len()));
        };
        let num = |s: &str| {
            s.trim()
                .parse()
                .map_err(|_| format!("clan: bad number {s:?}"))
        };
        if !name_ok(name) {
            return Err(format!("clan: bad name {name:?}"));
        }
        Ok(Self {
            name: name.to_owned(),
            emblem: num(emblem)?,
            bg: num(bg)?,
            points: num(points)?,
            wins: num(wins)?,
            losses: num(losses)?,
            members: members
                .split(',')
                .filter(|m| !m.trim().is_empty())
                .map(|m| m.trim().to_owned())
                .collect(),
        })
    }

    /// Records a clan war (`score` 1 win, 0.5 draw, 0 loss) against a clan of `rival` points and
    /// returns the points gained: Elo with the K factor of the games played so far.
    pub fn settle(&mut self, rival: u32, score: f32) -> i32 {
        let expect = 1.0 / (1.0 + 10f32.powf((rival as f32 - self.points as f32) / ELO_SCALE));
        let delta = (k_factor(self.wins + self.losses) * (score - expect)).round() as i32;
        self.points = (self.points as i32 + delta).max(0) as u32;
        if score > 0.5 {
            self.wins += 1;
        } else if score < 0.5 {
            self.losses += 1;
        }
        delta
    }

    /// `1` = best, among this clan and the rivals, and how many clans there are.
    pub fn ranking(&self, rivals: &[Rival]) -> (usize, usize) {
        let ahead = rivals.iter().filter(|r| r.points > self.points).count();
        (ahead + 1, rivals.len() + 1)
    }
}

/// Handles not worn by `members` (and the player), for a recruit.
fn free_handles<'a>(
    members: &'a [String],
    player: &'a str,
) -> impl Iterator<Item = &'static str> + 'a {
    CLAN_HANDLES
        .into_iter()
        .filter(move |h| *h != player && !members.iter().any(|m| m == h))
}

impl Profile {
    /// Founds the clan (`messages.xml` 1107 "Clan created"); the error texts are the retail ones
    /// (`cserror.xml` 30032..30051, `messages.xml` 1111).
    pub fn create_clan(
        &mut self,
        name: &str,
        (emblem, bg): (u32, u32),
        rivals: &[Rival],
    ) -> Result<(), String> {
        if self.clan.is_some() {
            return Err("You have already joined a clan.".into());
        }
        if !name_ok(name) {
            return Err("The clan name is incorrect.".into());
        }
        if rivals.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
            return Err("The clan name is already in use.".into());
        }
        if self.level() < CREATE_LEVEL {
            return Err("Only level 10 or higher can create a clan.".into());
        }
        if self.bounty < CREATE_BOUNTY {
            return Err("Insufficient bounty (20,000 BT) for clan creation.".into());
        }
        self.bounty -= CREATE_BOUNTY;
        let members: Vec<String> = free_handles(&[], &self.name)
            .take(FOUNDERS)
            .map(String::from)
            .collect();
        self.clan = Some(Clan {
            name: name.into(),
            emblem,
            bg,
            points: START_POINTS,
            wins: 0,
            losses: 0,
            members,
        });
        Ok(())
    }

    pub fn rename_clan(&mut self, name: &str, rivals: &[Rival]) -> Result<(), String> {
        let clan = self
            .clan
            .as_mut()
            .ok_or("You are not a member of any clan.")?;
        if !name_ok(name) {
            return Err("The clan name is incorrect.".into());
        }
        if rivals.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
            return Err("The clan name is already in use.".into());
        }
        clan.name = name.into();
        Ok(())
    }

    /// Adds a bot member ("A new member has joined the clan.", `messages.xml` 1115).
    pub fn recruit(&mut self) -> Result<(), String> {
        let player = self.name.clone();
        let clan = self
            .clan
            .as_mut()
            .ok_or("You are not a member of any clan.")?;
        if clan.members.len() >= MAX_BOTS {
            return Err("Cannot add an additional clan member.".into());
        }
        let h = free_handles(&clan.members, &player)
            .next()
            .ok_or("No handle left.")?;
        clan.members.push(h.into());
        Ok(())
    }

    /// Removes the newest bot member; a war needs [`WAR_SIZE`] members with the leader.
    pub fn kick(&mut self) -> Result<(), String> {
        let clan = self
            .clan
            .as_mut()
            .ok_or("You are not a member of any clan.")?;
        if clan.members.len() < WAR_SIZE {
            return Err(format!("A clan war needs {WAR_SIZE} members."));
        }
        clan.members.pop();
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Emblem widget shared by the menu and the HUD.

/// A square emblem on its background.
pub fn mark(art: &ClanArt, emblem: u32, bg: u32, size: f32) -> impl Bundle + use<> {
    (
        Node {
            width: px(size),
            height: px(size),
            flex_shrink: 0.0,
            ..default()
        },
        art.back(bg),
        children![(
            Node {
                width: percent(100),
                height: percent(100),
                ..default()
            },
            art.icon(emblem),
        )],
    )
}

fn line(s: impl Into<String>, font: TextFont, color: Color) -> (Text, TextFont, TextColor) {
    (Text::new(s), font, TextColor(color))
}

// ---------------------------------------------------------------------------------------------
// The menu's CLAN page.

/// The menu page's editing state: the name being typed, the emblem picked while there is no clan.
#[derive(Resource, Default, Clone, PartialEq)]
pub(crate) struct Ui {
    draft: String,
    typing: bool,
    emblem: usize,
    back: usize,
    msg: String,
    /// "Leave" was pressed once and waits for its confirmation.
    sure: bool,
}

impl Ui {
    /// The name box has the keyboard (the menu leaves Enter and the F keys alone).
    pub(crate) fn typing(&self) -> bool {
        self.typing
    }
}

#[derive(Component, Clone, Copy)]
enum Act {
    Emblem(i32),
    Back(i32),
    Name,
    Create,
    Rename,
    Recruit,
    Kick,
    Leave,
}

#[derive(Component, Clone, Copy)]
enum Txt {
    Name,
    Msg,
    Emblem,
    Back,
    Wins,
    Losses,
    Points,
    Rank,
}

/// Shown only while the profile has (`true`) or lacks (`false`) a clan.
#[derive(Component)]
struct Show(bool);

/// The ranking table's rows live here.
#[derive(Component)]
struct Table;

/// The member tiles live here.
#[derive(Component)]
struct Members;

/// The name well (tinted while it takes keys).
#[derive(Component)]
struct NameBox;

/// The segment bar of the emblem (`false`) or background (`true`) stepper: the position in the list.
#[derive(Component)]
struct Pos(bool);

/// The big emblem on the page (its first child is the emblem on top of the background).
#[derive(Component)]
struct Preview;

/// The `Start` of a clan war with no clan sends the player here (`messages.xml` 1112).
const NO_CLAN: &str = "You are not a member of any clan.";

pub(crate) fn fill(p: &mut ChildSpawnerCommands, clan: &ClanArt) {
    // `‹ NAME ... value ›` over a segment bar of the position in the list: the MATCH stepper well.
    let stepper = |c: &mut ChildSpawnerCommands,
                   name: &str,
                   t: Txt,
                   back: bool,
                   step: fn(i32) -> Act,
                   n: usize| {
        c.spawn((
            Node {
                width: percent(100),
                align_items: AlignItems::Center,
                column_gap: px(8),
                padding: UiRect::all(px(10)),
                ..default()
            },
            shape(Cut::Notch(8), RAISED),
        ))
        .with_children(|w| {
            w.spawn(button(44.0, 44.0, "‹", 22.0, step(-1)));
            w.spawn(Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                flex_direction: FlexDirection::Column,
                row_gap: px(8),
                padding: UiRect::horizontal(px(8)),
                ..default()
            })
            .with_children(|m| {
                m.spawn(Node {
                    width: percent(100),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Baseline,
                    ..default()
                })
                .with_children(|r| {
                    r.spawn(caption(name, 13.0));
                    r.spawn((t, line("", strong(19.0), INK)));
                });
                m.spawn((Pos(back), segs(n, 0, 6.0, 2.0)));
            });
            w.spawn(button(44.0, 44.0, "›", 22.0, step(1)));
        });
    };
    let tile = |c: &mut ChildSpawnerCommands, name: &str, t: Txt| {
        c.spawn((
            Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                padding: UiRect::axes(px(16), px(10)),
                ..default()
            },
            shape(Cut::Notch(10), RAISED),
        ))
        .with_children(|t_| {
            t_.spawn(caption(name, 12.0));
            t_.spawn((t, line("", digits(28.0), INK)));
        });
    };
    p.spawn((
        Node {
            width: px(900),
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            padding: UiRect::all(px(22)),
            ..default()
        },
        shape(Cut::Chamfer(18), crate::ui::SURFACE),
    ))
    .with_children(|m| {
        m.spawn(section(1, "CLAN"));
        m.spawn(Node {
            column_gap: px(24),
            ..default()
        })
        .with_children(|r| {
            // the emblem, large in a chamfered frame
            r.spawn((
                Node {
                    padding: UiRect::all(px(12)),
                    flex_shrink: 0.0,
                    ..default()
                },
                shape(Cut::Chamfer(18), RAISED),
                children![(
                    Preview,
                    mark(clan, clan.emblems[0].id, clan.backgrounds[0].id, 216.0)
                )],
            ));
            r.spawn(Node {
                flex_grow: 1.0,
                flex_basis: px(0),
                flex_direction: FlexDirection::Column,
                row_gap: px(10),
                ..default()
            })
            .with_children(|c| {
                // The clan's name: click to type (a new name while creating, or to rename).
                c.spawn((
                    Button,
                    Act::Name,
                    NameBox,
                    Node {
                        width: percent(100),
                        height: px(72),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::Center,
                        row_gap: px(2),
                        padding: UiRect::horizontal(px(18)),
                        ..default()
                    },
                    shape(Cut::Notch(10), RAISED),
                    children![
                        caption("Clan name", 13.0),
                        (Txt::Name, line("", display(34.0), INK), tracking(0.02, 34.0))
                    ],
                ));
                stepper(c, "Emblem", Txt::Emblem, false, Act::Emblem, clan.emblems.len());
                stepper(c, "Background", Txt::Back, true, Act::Back, clan.backgrounds.len());
            });
        });
        m.spawn((
            Show(false),
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(14),
                ..default()
            },
        ))
        .with_children(|c| {
            c.spawn((
                line(
                    format!(
                        "Clan creation requires level {CREATE_LEVEL} or higher and 20,000 BT, a unique name of up to {NAME_MAX} characters and {FOUNDERS} founding members (bots join for you). Click the name box and type."
                    ),
                    body(16.0),
                    DIM,
                ),
                Node {
                    width: percent(100),
                    ..default()
                },
            ));
            c.spawn(primary(260.0, 56.0, "CREATE", 20.0, Act::Create));
        });
        m.spawn((
            Show(true),
            Node {
                column_gap: px(8),
                ..default()
            },
        ))
        .with_children(|r| {
            for (label, act) in [
                ("RENAME", Act::Rename),
                ("RECRUIT", Act::Recruit),
                ("KICK", Act::Kick),
                ("LEAVE", Act::Leave),
            ] {
                r.spawn(button(150.0, 44.0, label, 16.0, act));
            }
        });
        m.spawn((Txt::Msg, line("", body(15.0), crate::ui::DANGER)));
        m.spawn((
            Show(true),
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(10),
                ..default()
            },
        ))
        .with_children(|c| {
            c.spawn(Node {
                column_gap: px(8),
                ..default()
            })
            .with_children(|r| {
                tile(r, "Wins", Txt::Wins);
                tile(r, "Losses", Txt::Losses);
                tile(r, "Points", Txt::Points);
                tile(r, "Ranking", Txt::Rank);
            });
            c.spawn(caption("Members", 13.0));
            c.spawn((
                Members,
                Node {
                    width: px(856),
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: px(8),
                    row_gap: px(6),
                    ..default()
                },
            ));
        });
    });
    p.spawn((
        Node {
            width: px(956),
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            padding: UiRect::all(px(22)),
            ..default()
        },
        shape(Cut::Chamfer(18), crate::ui::SURFACE),
    ))
    .with_children(|m| {
        m.spawn(section(2, "RANKING"));
        m.spawn(Node {
            width: percent(100),
            column_gap: px(12),
            padding: UiRect::horizontal(px(14)),
            ..default()
        })
        .with_children(|h| {
            for (s, w) in [("Rank", 44.0), ("Clan", 0.0), ("Points", 90.0)] {
                let node = if w > 0.0 {
                    Node {
                        width: px(w),
                        ..default()
                    }
                } else {
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        ..default()
                    }
                };
                let justify = if s == "Points" {
                    Justify::Right
                } else {
                    Justify::Left
                };
                h.spawn((
                    caption(s, 12.0),
                    node,
                    TextLayout {
                        justify,
                        ..default()
                    },
                ));
            }
        });
        m.spawn((
            Table,
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                ..default()
            },
        ));
    });
}

pub struct ClanMenuPlugin;

impl Plugin for ClanMenuPlugin {
    fn build(&self, app: &mut App) {
        let draft = app.world().resource::<Profile>().clan.as_ref();
        let draft = draft.map(|c| c.name.clone()).unwrap_or_default();
        app.insert_resource(Ui { draft, ..default() })
            // `shop::ShopPlugin`'s system saves the profile after any change
            .add_systems(Update, (act, typing, refresh).chain().in_set(MenuSystems));
    }
}

/// The emblem and background shown: the clan's, or the ones being picked for a new clan.
fn current(art: &ClanArt, ui: &Ui, profile: &Profile) -> (u32, u32) {
    match &profile.clan {
        Some(c) => (c.emblem, c.bg),
        None => (art.emblems[ui.emblem].id, art.backgrounds[ui.back].id),
    }
}

/// Moves the emblem (or background) by `d`: of the clan, or of the one being created.
fn cycle(art: &ClanArt, ui: &mut Ui, profile: &mut Profile, back: bool, d: i32) {
    let list = if back { &art.backgrounds } else { &art.emblems };
    let n = list.len() as i32;
    match profile.clan.as_mut() {
        Some(c) => {
            let id = if back { &mut c.bg } else { &mut c.emblem };
            let at = list.iter().position(|e| e.id == *id).unwrap_or(0) as i32;
            *id = list[(at + d).rem_euclid(n) as usize].id;
        }
        None => {
            let ix = if back { &mut ui.back } else { &mut ui.emblem };
            *ix = (*ix as i32 + d).rem_euclid(n) as usize;
        }
    }
}

fn act(
    clicks: Query<(&Interaction, &Act), Changed<Interaction>>,
    art: Res<ClanArt>,
    mut ui: ResMut<Ui>,
    mut profile: ResMut<Profile>,
    mut toasts: MessageWriter<crate::menu::Toast>,
) {
    for (i, a) in &clicks {
        if *i != Interaction::Pressed {
            continue;
        }
        ui.typing = matches!(a, Act::Name);
        let confirm = matches!(a, Act::Leave) && ui.sure;
        ui.sure = matches!(a, Act::Leave) && !confirm;
        // `Ok` is the confirmation toast (empty: none), `Err` the inline error
        let result: Result<&str, String> = match *a {
            Act::Emblem(d) | Act::Back(d) => {
                let back = matches!(a, Act::Back(_));
                cycle(&art, &mut ui, &mut profile, back, d);
                Ok("")
            }
            Act::Name => Ok(""),
            Act::Create => {
                let pick = current(&art, &ui, &profile);
                let name = ui.draft.clone();
                profile
                    .create_clan(&name, pick, &art.rivals)
                    .map(|()| "CLAN CREATED")
            }
            Act::Rename => {
                let name = ui.draft.clone();
                profile
                    .rename_clan(&name, &art.rivals)
                    .map(|()| "CLAN RENAMED")
            }
            Act::Recruit => profile.recruit().map(|()| "MEMBER JOINED"),
            Act::Kick => profile.kick().map(|()| "MEMBER REMOVED"),
            Act::Leave if confirm => {
                profile.clan = None;
                ui.draft.clear();
                Ok("YOU LEFT THE CLAN")
            }
            Act::Leave if profile.clan.is_some() => Ok("PRESS LEAVE AGAIN TO CONFIRM"),
            Act::Leave => Err(NO_CLAN.to_owned()),
        };
        if let Ok(t) = result
            && !t.is_empty()
        {
            toasts.write(crate::menu::Toast(t.into()));
        }
        ui.msg = result.err().unwrap_or_default();
    }
}

/// Typing into the name box.
fn typing(mut keys: MessageReader<KeyboardInput>, mut ui: ResMut<Ui>) {
    for k in keys.read() {
        if k.state != ButtonState::Pressed || !ui.typing {
            continue;
        }
        match k.key_code {
            KeyCode::Backspace => drop(ui.draft.pop()),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Tab => ui.typing = false,
            _ => {
                for c in k.text.iter().flat_map(|t| t.chars()) {
                    if ui.draft.chars().count() < NAME_MAX && name_char(c) {
                        ui.draft.push(c);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn refresh(
    mut commands: Commands,
    art: Res<ClanArt>,
    ui: Res<Ui>,
    profile: Res<Profile>,
    mut texts: Query<(&Txt, &mut Text, &mut TextColor)>,
    mut shows: Query<(&Show, &mut Node)>,
    mut name_box: Query<&mut ImageNode, With<NameBox>>,
    mut bars: Query<(&Pos, &mut Segs)>,
    mut preview: Query<(&mut ImageNode, &Children), (With<Preview>, Without<NameBox>)>,
    mut icons: Query<&mut ImageNode, (Without<Preview>, Without<NameBox>)>,
    table: Query<Entity, With<Table>>,
    members: Query<Entity, With<Members>>,
    fresh: Query<(), Added<Table>>,
    mut last: Local<Option<(Option<Clan>, Ui)>>,
) {
    // the menu page was rebuilt (a new visit): the cached key no longer describes it
    if !fresh.is_empty() {
        *last = None;
    }
    let key = (profile.clan.clone(), ui.clone());
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    let (emblem, bg) = current(&art, &ui, &profile);
    let name_of = |list: &[Entry], id: u32| {
        list.iter()
            .find(|e| e.id == id)
            .map_or_else(String::new, |e| e.name.clone())
    };
    let at = |list: &[Entry], id: u32| list.iter().position(|e| e.id == id).map_or(0, |i| i + 1);
    let clan = profile.clan.as_ref();
    let (rank, of) = clan.map_or((0, 0), |c| c.ranking(&art.rivals));
    for (t, mut text, mut color) in &mut texts {
        let s = match t {
            Txt::Name if ui.typing => format!("{}_", ui.draft),
            Txt::Name if ui.draft.is_empty() => "(type a name)".into(),
            Txt::Name => ui.draft.clone(),
            Txt::Msg => ui.msg.clone(),
            Txt::Emblem => name_of(&art.emblems, emblem),
            Txt::Back => name_of(&art.backgrounds, bg),
            Txt::Wins => clan.map_or(0, |c| c.wins).to_string(),
            Txt::Losses => clan.map_or(0, |c| c.losses).to_string(),
            Txt::Points => clan.map_or(0, |c| c.points).to_string(),
            Txt::Rank => format!("{rank} / {of}"),
        };
        if text.0 != s {
            text.0 = s;
        }
        if matches!(t, Txt::Name) {
            let c = if ui.draft.is_empty() && !ui.typing {
                DIM
            } else {
                INK
            };
            if color.0 != c {
                color.0 = c;
            }
        }
    }
    for (h, mut n) in &mut shows {
        n.display = if h.0 == clan.is_some() {
            Display::Flex
        } else {
            Display::None
        };
    }
    if let Ok(mut b) = name_box.single_mut() {
        b.color = if ui.typing { EDGE } else { RAISED };
    }
    for (Pos(back), mut segs) in &mut bars {
        let lit = if *back {
            at(&art.backgrounds, bg)
        } else {
            at(&art.emblems, emblem)
        };
        if segs.lit != lit {
            segs.lit = lit;
        }
    }
    for (mut back, kids) in &mut preview {
        *back = art.back(bg);
        if let Some(mut icon) = kids.first().and_then(|k| icons.get_mut(*k).ok()) {
            *icon = art.icon(emblem);
        }
    }
    if let Ok(members) = members.single() {
        commands
            .entity(members)
            .despawn_children()
            .with_children(|g| {
                let leader = std::iter::once(("LEADER", profile.name.as_str()));
                let rest = clan.into_iter().flat_map(|c| {
                    c.members
                        .iter()
                        .enumerate()
                        .map(|(i, m)| (if i == 0 { "OFFICER" } else { "MEMBER" }, m.as_str()))
                });
                for (role, name) in leader.chain(rest) {
                    g.spawn((
                        Node {
                            width: px(420),
                            height: px(36),
                            align_items: AlignItems::Center,
                            column_gap: px(12),
                            padding: UiRect::horizontal(px(14)),
                            ..default()
                        },
                        shape(Cut::Notch(8), RAISED),
                        children![
                            (
                                line(
                                    role,
                                    mono(12.0),
                                    if role == "LEADER" { ACCENT } else { DIM }
                                ),
                                tracking(0.14, 12.0),
                                Node {
                                    width: px(74),
                                    ..default()
                                },
                            ),
                            line(name, compact(17.0), TEXT),
                        ],
                    ));
                }
            });
    }
    let Ok(table) = table.single() else { return };
    let mut rows: Vec<(String, u32, u32, u32, bool)> = art
        .rivals
        .iter()
        .map(|r| (r.name.clone(), r.points, r.emblem, r.bg, false))
        .collect();
    if let Some(c) = clan {
        rows.push((c.name.clone(), c.points, c.emblem, c.bg, true));
    }
    rows.sort_by_key(|r| (std::cmp::Reverse(r.1), !r.4));
    commands
        .entity(table)
        .despawn_children()
        .with_children(|t| {
            for (i, (name, points, emblem, bg, you)) in rows.iter().enumerate() {
                // the player's clan is filled with the accent, like a chosen tile
                let (fill, index, ink) = if *you {
                    (ACCENT, ON_ACCENT, ON_ACCENT)
                } else {
                    (RAISED, MUTE, INK)
                };
                t.spawn((
                    Node {
                        width: percent(100),
                        height: px(42),
                        align_items: AlignItems::Center,
                        column_gap: px(12),
                        padding: UiRect::horizontal(px(14)),
                        ..default()
                    },
                    shape(Cut::Notch(8), fill),
                ))
                .with_children(|r| {
                    r.spawn((
                        line(format!("{:02}", i + 1), digits(18.0), index),
                        Node {
                            width: px(44),
                            ..default()
                        },
                    ));
                    r.spawn(mark(&art, *emblem, *bg, 28.0));
                    r.spawn((
                        line(name.clone(), strong(18.0), ink),
                        Node {
                            flex_grow: 1.0,
                            flex_basis: px(0),
                            ..default()
                        },
                    ));
                    r.spawn((
                        line(points.to_string(), digits(18.0), ink),
                        TextLayout {
                            justify: Justify::Right,
                            ..default()
                        },
                        Node {
                            width: px(90),
                            ..default()
                        },
                    ));
                });
            }
        });
}

/// Called by the menu when Start is pressed for a clan war without a clan: opens the CLAN page.
pub(crate) fn need_clan(state: &mut State, ui: &mut Ui) {
    state.page = Page::Clan;
    ui.msg = NO_CLAN.into();
}

// ---------------------------------------------------------------------------------------------
// The clan war in game.

/// One side of the war: the clan and its four fighters.
#[derive(Clone, Debug)]
pub struct Side {
    pub name: String,
    pub emblem: u32,
    pub bg: u32,
    pub points: u32,
    /// Who fights, the player first on the player's side.
    pub members: Vec<String>,
}

/// The running clan war (inserted at startup in `Mode::ClanWar`): `sides[0]` is the player's
/// clan (Red), `sides[1]` the rival (Blue).
#[derive(Resource)]
pub struct ClanWar {
    pub sides: [Side; 2],
    /// Points gained once the match is settled.
    pub delta: Option<i32>,
    next: [usize; 2],
}

/// An actor of the war: its side and its name without the clan (the HUD's kill feed shows the
/// side's emblem by it).
#[derive(Component)]
pub(crate) struct Member {
    pub side: usize,
    pub name: String,
}

#[derive(Component)]
struct Overlay;

#[derive(Component)]
struct Strip;

#[derive(Component)]
struct Points(usize);

pub struct ClanPlugin;

impl Plugin for ClanPlugin {
    fn build(&self, app: &mut App) {
        let war = |rules: Option<Res<Rules>>| rules.is_some_and(|r| r.mode == Mode::ClanWar);
        app.add_systems(MatchStart, setup.run_if(war)).add_systems(
            Update,
            (
                tag,
                overlay.run_if(not(any_with_component::<Overlay>)),
                attach.run_if(not(any_with_component::<Strip>)),
                strip,
                settle,
            )
                .run_if(resource_exists::<ClanWar>)
                .in_set(MatchSystems),
        );
    }
}

fn setup(
    mut commands: Commands,
    level: Res<Level>,
    profile: Res<Profile>,
    mut images: ResMut<Assets<Image>>,
) {
    let art = ClanArt::load(&level.vfs, &mut images).unwrap_or_else(|e| panic!("clan data: {e}"));
    let Some(me) = &profile.clan else {
        error!("clan war without a clan: create one in the menu's CLAN page");
        return;
    };
    let rival = pick_rival(&art.rivals, me.points, me.wins + me.losses);
    let fighters = std::iter::once(profile.name.clone()).chain(me.members.iter().cloned());
    let war = ClanWar {
        sides: [
            Side {
                name: me.name.clone(),
                emblem: me.emblem,
                bg: me.bg,
                points: me.points,
                members: fighters.take(WAR_SIZE).collect(),
            },
            Side {
                name: rival.name.clone(),
                emblem: rival.emblem,
                bg: rival.bg,
                points: rival.points,
                members: rival.members.clone(),
            },
        ],
        delta: None,
        next: [1, 0],
    };
    info!(
        "clan war: {} ({} points) against {} ({} points)",
        war.sides[0].name, war.sides[0].points, war.sides[1].name, war.sides[1].points
    );
    commands.insert_resource(war);
    commands.insert_resource(art);
}

/// Names the actors after the clans: Red is the player's clan (the player first, then its bot
/// members), Blue the rival; `Phoenix.Ash` in the scoreboard.
fn tag(
    mut commands: Commands,
    mut war: ResMut<ClanWar>,
    mut actors: Query<(Entity, &Team, Has<Player>, &mut Name), Added<Team>>,
) {
    for (e, team, player, mut name) in &mut actors {
        let side = (*team == Team::Blue) as usize;
        let at = if player { 0 } else { war.next[side] };
        if !player {
            war.next[side] += 1;
        }
        let who = war.sides[side]
            .members
            .get(at)
            .cloned()
            .unwrap_or_else(|| name.as_str().to_owned());
        *name = Name::new(format!("{}.{who}", war.sides[side].name));
        commands.entity(e).insert(Member { side, name: who });
    }
}

/// The HUD additions: the header's emblems and names beside the clock (the scoreboard's clan strip
/// is [`attach`]ed; the emblem kill feed is the HUD's, silent while a war runs).
fn overlay(
    mut commands: Commands,
    war: Res<ClanWar>,
    art: Res<ClanArt>,
    cameras: Query<Entity, With<Camera3d>>,
) {
    let Ok(camera) = cameras.single() else { return };
    // Beside the 460 px clock bar of the HUD (centred, 8 px from the top, 40 px high); the name
    // sits under the emblem so a long one stays clear of the "Kills / Deaths" text at the left.
    let side = |s: &Side, i: usize| {
        let at = if i == 0 { -250.0 - 120.0 } else { 250.0 };
        (
            Node {
                position_type: PositionType::Absolute,
                left: percent(50),
                margin: UiRect::left(px(at)),
                top: px(4),
                width: px(120),
                align_items: if i == 0 {
                    AlignItems::FlexEnd
                } else {
                    AlignItems::FlexStart
                },
                flex_direction: FlexDirection::Column,
                ..default()
            },
            children![
                mark(&art, s.emblem, s.bg, 48.0),
                (line(&s.name, strong(18.0), INK), shadow()),
            ],
        )
    };
    commands
        .spawn((
            Overlay,
            UiTargetCamera(camera),
            GlobalZIndex(5),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
        ))
        .with_children(|r| {
            r.spawn(side(&war.sides[0], 0));
            r.spawn(side(&war.sides[1], 1));
        });
}

/// The clan strip hangs over the scoreboard's top right as its child, so it follows the board's
/// place and scale and shows with it.
fn attach(
    mut commands: Commands,
    war: Res<ClanWar>,
    art: Res<ClanArt>,
    board: Query<Entity, With<crate::hud::BoardRoot>>,
) {
    let Ok(board) = board.single() else { return };
    let side = |s: &Side, i: usize| {
        (
            Node {
                align_items: AlignItems::Center,
                column_gap: px(8),
                ..default()
            },
            children![
                mark(&art, s.emblem, s.bg, 32.0),
                (
                    Points(i),
                    line(format!("{}  {}", s.name, s.points), strong(18.0), INK),
                    shadow()
                )
            ],
        )
    };
    commands.entity(board).with_children(|b| {
        b.spawn((
            Strip,
            Node {
                position_type: PositionType::Absolute,
                top: px(-44),
                right: px(0),
                column_gap: px(24),
                ..default()
            },
            children![side(&war.sides[0], 0), side(&war.sides[1], 1)],
        ));
    });
}

/// The clan strip's points text carries each clan's points; once the war is settled the player's
/// shows the gain.
fn strip(war: Res<ClanWar>, profile: Res<Profile>, mut texts: Query<(&Points, &mut Text)>) {
    for (Points(i), mut t) in &mut texts {
        let s = &war.sides[*i];
        let text = match (*i, war.delta, &profile.clan) {
            (0, Some(d), Some(c)) => format!("{}  {} ({d:+})", s.name, c.points),
            _ => format!("{}  {}", s.name, s.points),
        };
        if t.0 != text {
            t.0 = text;
        }
    }
}

/// The match is over and its result paid: records the war in the clan (Elo points, win/loss) and
/// pays the clan-war XP bonus through [`Reward`]. **Observed** (a commented-out tip in
/// `tips.xml`): "in a clan war the EXP gain is 1.5 times, with no loss for level differences",
/// so the war's earnings so far get half again as XP; bounty is not mentioned and stays as is.
fn settle(
    clock: Res<Clock>,
    gain: Res<MatchGain>,
    mut war: ResMut<ClanWar>,
    mut profile: ResMut<Profile>,
    mut rewards: MessageWriter<Reward>,
) {
    let Some(headline) = &clock.over else { return };
    if war.delta.is_some() || !gain.done {
        return;
    }
    let score = match headline.as_str() {
        "VICTORY" => 1.0,
        "DEFEAT" => 0.0,
        _ => 0.5,
    };
    let Some(clan) = profile.clan.as_mut() else {
        return;
    };
    let before = clan.points;
    let delta = clan.settle(war.sides[1].points, score);
    info!(
        "clan war {headline}: {} {before} -> {} points ({delta:+}) against {} ({}), won {} lost {}, clan EXP bonus +{}",
        clan.name,
        clan.points,
        war.sides[1].name,
        war.sides[1].points,
        clan.wins,
        clan.losses,
        gain.xp / 2
    );
    war.delta = Some(delta);
    rewards.write(Reward {
        xp: gain.xp / 2,
        ..default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<XML id="ClanIconInfo">
  <CLANICONINFO><ICONID>C1000001</ICONID><SOURCE>ClanIcon_00.png</SOURCE><OFFSET>21</OFFSET><EMBLEM>TRUE</EMBLEM><NAME>STR:CLAN_ICON_1000001</NAME><VISIBLE>TRUE</VISIBLE></CLANICONINFO>
  <CLANICONINFO><ICONID>C1000050</ICONID><SOURCE>ClanIcon_00.png</SOURCE><OFFSET>50</OFFSET><EMBLEM>TRUE</EMBLEM><NAME>STR:CLAN_ICON_1000050</NAME><VISIBLE>FALSE</VISIBLE></CLANICONINFO>
  <CLANICONINFO><ICONID>C2000003</ICONID><SOURCE>ClanBG_00.png</SOURCE><OFFSET>3</OFFSET><EMBLEM>FALSE</EMBLEM><NAME>STR:CLAN_BG_2000003</NAME><VISIBLE>TRUE</VISIBLE></CLANICONINFO>
</XML>"#;

    fn art() -> (Vec<Entry>, Vec<Entry>) {
        let names = [
            ("CLAN_ICON_1000001", "FLEX(Gold)"),
            ("CLAN_ICON_1000050", "hidden"),
            ("CLAN_BG_2000003", "Brushed Steel(Silver)"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
        parse_icons(XML, &names).unwrap()
    }

    #[test]
    fn icons_and_rivals() {
        let (emblems, backs) = art();
        assert_eq!(emblems.len(), 1);
        assert_eq!((emblems[0].id, emblems[0].cell), (1000001, 21));
        assert_eq!(backs[0].id, 2000003);
        assert_eq!(ClanArt::rect(21), Rect::new(100.0, 200.0, 200.0, 300.0));
        let r = rivals(&emblems, &backs);
        assert_eq!(
            (r[0].name.as_str(), r[0].emblem, r[0].points),
            ("FLEX", 1000001, 700)
        );
        assert_eq!(pick_rival(&r, 5000, 0).name, "FLEX");
    }

    /// Newer Steam data: DDS atlases, a second emblem atlas and a visible entry without text.
    #[test]
    fn newer_steam_data() {
        let xml = r#"<XML id="ClanIconInfo">
  <CLANICONINFO><ICONID>C1000001</ICONID><SOURCE>ClanIcon_00.dds</SOURCE><OFFSET>21</OFFSET><EMBLEM>TRUE</EMBLEM><NAME>STR:CLAN_ICON_1000001</NAME><VISIBLE>TRUE</VISIBLE></CLANICONINFO>
  <CLANICONINFO><ICONID>C1000101</ICONID><SOURCE>ClanIcon_01.dds</SOURCE><OFFSET>0</OFFSET><EMBLEM>TRUE</EMBLEM><NAME>STR:CLAN_ICON_1000101</NAME><VISIBLE>TRUE</VISIBLE></CLANICONINFO>
  <CLANICONINFO><ICONID>C2000003</ICONID><SOURCE>ClanBG_00.dds</SOURCE><OFFSET>3</OFFSET><EMBLEM>FALSE</EMBLEM><NAME>STR:CLAN_BG_2000003</NAME><VISIBLE>TRUE</VISIBLE></CLANICONINFO>
  <CLANICONINFO><ICONID>C2000018</ICONID><SOURCE>ClanBG_00.dds</SOURCE><OFFSET>18</OFFSET><EMBLEM>FALSE</EMBLEM><NAME>STR:CLAN_BG_2000018</NAME><VISIBLE>TRUE</VISIBLE></CLANICONINFO>
</XML>"#;
        let names = [
            ("CLAN_ICON_1000001", "FLEX(Gold)"),
            ("CLAN_ICON_1000101", "Season(Gold)"),
            ("CLAN_BG_2000003", "Brushed Steel(Silver)"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
        let (emblems, backs) = parse_icons(xml, &names).unwrap();
        let sources: Vec<_> = emblems.iter().map(|e| e.source.as_str()).collect();
        assert_eq!(sources, ["clanicon_00.dds", "clanicon_01.dds"]);
        assert_eq!(backs.len(), 1, "the background without text is skipped");
        let bad = xml.replace(
            "ClanBG_00.dds</SOURCE><OFFSET>3",
            "../x.dds</SOURCE><OFFSET>3",
        );
        assert!(parse_icons(&bad, &names).is_err());
    }

    #[test]
    fn names_points_and_text() {
        assert!(name_ok("Phoenix_1") && name_ok("a b"));
        assert!(!name_ok("x") && !name_ok("ThirteenChars") && !name_ok("a|b") && !name_ok(" ab"));
        let mut c = Clan {
            name: "Phoenix".into(),
            emblem: 1000001,
            bg: 2000003,
            points: 1000,
            wins: 0,
            losses: 0,
            members: vec!["Ash".into(), "Bolt".into()],
        };
        assert_eq!(Clan::parse(&c.to_text()).unwrap(), c);
        assert!(Clan::parse("Phoenix|1|2|3").is_err() && Clan::parse("a|1|2|3|4|5|").is_err());
        // Equal rating: a win is worth K/2 = 25 in the first ten games, a loss costs as much.
        assert_eq!(c.settle(1000, 1.0), 25);
        assert_eq!((c.points, c.wins), (1025, 1));
        assert!(c.settle(1025, 0.0) < 0 && c.losses == 1);
        assert_eq!(k_factor(10), 50.0);
        assert_eq!(
            (k_factor(11), k_factor(50), k_factor(51)),
            (30.0, 30.0, 20.0)
        );
    }

    #[test]
    fn creating_needs_level_and_bounty() {
        let r = rivals(&art().0, &art().1);
        let mut p = Profile::new();
        let pick = (1000001, 2000003);
        assert!(
            p.create_clan("Phoenix", pick, &r)
                .unwrap_err()
                .contains("level 10")
        );
        p.xp = 10_000;
        assert!(
            p.create_clan("FLEX", pick, &r)
                .unwrap_err()
                .contains("in use")
        );
        p.create_clan("Phoenix", pick, &r).unwrap();
        assert_eq!(p.bounty, 0);
        let c = p.clan.as_ref().unwrap();
        assert_eq!((c.points, c.members.len()), (START_POINTS, FOUNDERS));
        assert!(
            p.create_clan("Other", pick, &r)
                .unwrap_err()
                .contains("already")
        );
        p.recruit().unwrap();
        assert_eq!(p.clan.as_ref().unwrap().members.len(), FOUNDERS + 1);
        while p.kick().is_ok() {}
        assert_eq!(p.clan.as_ref().unwrap().members.len(), WAR_SIZE - 1);
    }

    fn menu_app(p: Profile) -> App {
        let (emblems, backgrounds) = art();
        let rivals = rivals(&emblems, &backgrounds);
        let mut app = App::new();
        app.add_message::<KeyboardInput>()
            .add_message::<crate::menu::Toast>()
            .insert_resource(ClanArt {
                atlases: default(),
                emblems,
                backgrounds,
                rivals,
            })
            .insert_resource(Ui {
                draft: "Phoenix".into(),
                ..default()
            })
            .insert_resource(p)
            .add_systems(Update, (act, typing).chain());
        app
    }

    /// Create, rename and leave through the buttons' `Interaction`s, and typing into the name box.
    #[test]
    fn menu_creates_renames_and_leaves() {
        let mut p = Profile::new();
        p.xp = 10_000;
        let mut app = menu_app(p);
        let press = |app: &mut App, a: Act| {
            let e = app.world_mut().spawn((Interaction::Pressed, a)).id();
            app.update();
            app.world_mut().despawn(e);
        };
        press(&mut app, Act::Create);
        let clan = |app: &App| app.world().resource::<Profile>().clan.clone();
        assert_eq!(clan(&app).unwrap().name, "Phoenix");
        let toasts: Vec<String> = app
            .world_mut()
            .resource_mut::<Messages<crate::menu::Toast>>()
            .drain()
            .map(|t| t.0)
            .collect();
        assert_eq!(toasts, ["CLAN CREATED"]);
        assert!(app.world().resource::<Ui>().msg.is_empty());
        press(&mut app, Act::Name);
        let window = app.world_mut().spawn_empty().id();
        let key = |app: &mut App, code: KeyCode, text: Option<&str>| {
            app.world_mut().write_message(KeyboardInput {
                key_code: code,
                logical_key: bevy::input::keyboard::Key::Character(text.unwrap_or("").into()),
                state: ButtonState::Pressed,
                text: text.map(Into::into),
                repeat: false,
                window,
            });
            app.update();
        };
        key(&mut app, KeyCode::Backspace, None);
        key(&mut app, KeyCode::KeyX, Some("x"));
        key(&mut app, KeyCode::Backslash, Some("|"));
        assert_eq!(app.world().resource::<Ui>().draft, "Phoenix");
        key(&mut app, KeyCode::Backspace, None);
        key(&mut app, KeyCode::KeyX, Some("x"));
        assert_eq!(
            app.world().resource::<Ui>().draft,
            "Phoeni".to_owned() + "x"
        );
        key(&mut app, KeyCode::Enter, None);
        press(&mut app, Act::Rename);
        assert_eq!(clan(&app).unwrap().name, "Phoenix");
        press(&mut app, Act::Leave);
        assert!(clan(&app).is_some());
        press(&mut app, Act::Leave);
        assert!(clan(&app).is_none());
        press(&mut app, Act::Leave);
        assert_eq!(app.world().resource::<Ui>().msg, NO_CLAN);
    }

    /// The war's end: points move once, the XP bonus is a `Reward` of half the match's XP.
    #[test]
    fn war_settles_once() {
        let mut p = Profile::new();
        p.clan = Some(Clan::parse("Phoenix|1000001|2000003|1000|0|0|Aegis,Basalt,Corvus").unwrap());
        let side = |name: &str, points| Side {
            name: name.into(),
            emblem: 0,
            bg: 0,
            points,
            members: vec![],
        };
        let mut app = App::new();
        app.add_message::<Reward>()
            .insert_resource(p)
            .insert_resource(Clock {
                over: Some("VICTORY".into()),
                ..default()
            })
            .insert_resource(MatchGain {
                xp: 60,
                done: true,
                ..default()
            })
            .insert_resource(ClanWar {
                sides: [side("Phoenix", 1000), side("REX", 700)],
                delta: None,
                next: [1, 0],
            })
            .add_systems(Update, settle);
        app.update();
        app.update();
        let clan = app.world().resource::<Profile>().clan.clone().unwrap();
        // Expected score vs 300 points lower is 0.849: K 50 x 0.151 rounds to 8.
        assert_eq!((clan.points, clan.wins, clan.losses), (1008, 1, 0));
        assert_eq!(app.world().resource::<ClanWar>().delta, Some(8));
        let rewards: Vec<u32> = app
            .world_mut()
            .resource_mut::<Messages<Reward>>()
            .drain()
            .map(|r| r.xp)
            .collect();
        assert_eq!(rewards, [30]);
    }
}
