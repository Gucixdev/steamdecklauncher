//! Spike: the installed Steam games and the compatibility tool each one uses, on lazyUI-rs in a native Wayland window.
//! Enter on a game picks its tool (config.vdf is written atomically with a backup, and refused while Steam runs).
//! F2 edits the launch options, F3 lists the installed tools (size, games using each).
//! Gamepad: d-pad moves, shoulders switch between the filter and the list, B (esc) goes back, and quits from the games. `cargo run --example lz_games`
use lazyui::gui::{panel, raster::Raster};
use lazyui::prelude::*;
use lazyui::wl::{self, seat::Seat, window::Window, wire};
use std::path::{Path, PathBuf};
use steamdecklauncher::{games, install, steam};

/// One row per game: the name, the tool Steam is told to use (the default tool, appid 0, when there is none), and the
/// launch options when it has any.
pub fn rows(root: &Path) -> Vec<(u64, String)> {
    let map = games::mapping(root);
    let opts = games::launch_options(root);
    let default = map.get(&0).cloned().unwrap_or_else(|| "(steam default)".into());
    games::games(root)
        .into_iter()
        .map(|g| {
            let tool = map.get(&g.appid).unwrap_or(&default);
            let row = match opts.get(&g.appid) {
                Some(o) => format!("{}\t{}  {}", g.name, tool, o),
                None => format!("{}\t{}", g.name, tool),
            };
            (g.appid, row)
        })
        .collect()
}

const SPEC: &str = "col\n  pages bind=view\n    col\n      searchbar id=q prompt=\"/ \" bind=query size=1\n      list id=games filter=query size=fill\n    list id=tools\n    list id=installed\n  text id=status bind=status size=1\n  dialog id=opts bind=opts title=\"Launch options\" from=otext field=oname buttons=\"OK,Cancel\"\n";

/// The games page and the tool picker behind it: Enter on a game opens the picker, Enter on a tool writes Steam's
/// config (it refuses while Steam runs, since Steam would undo it), esc or B goes back.
pub struct Deck {
    root: PathBuf,
    games: Vec<(u64, String)>,
    /// what Steam can be told to use: Valve's Proton builds and the installed custom tools
    tools: Vec<String>,
    /// the game whose tool is being picked
    picking: Option<u64>,
    /// the game whose launch options are in the dialog
    editing: Option<u64>,
    /// the installed-tools page is open
    viewing: bool,
    check_steam: bool,
}

impl Deck {
    pub fn new(root: PathBuf, check_steam: bool) -> Deck {
        let mut tools = games::valve_tools(&root);
        for t in install::list_installed_with(&root.join("compatibilitytools.d"), false) {
            if !tools.contains(&t.tool) {
                tools.push(t.tool);
            }
        }
        Deck { games: rows(&root), root, tools, picking: None, editing: None, viewing: false, check_steam }
    }

    pub fn show(&self, ui: &mut Ui, msg: &str) {
        ui.set_list("games", self.games.iter().map(|r| r.1.clone()).collect());
        ui.set_text("status", msg);
    }

    pub fn handle(&mut self, ui: &mut Ui, e: &UiEvent) {
        match (e.id.as_str(), e.kind.as_str()) {
            ("games", "activate") => {
                if let Some((id, row)) = usize::try_from(e.index).ok().and_then(|i| self.games.get(i)) {
                    self.picking = Some(*id);
                    let mut labels = vec!["(Steam default)".to_string()];
                    labels.extend(self.tools.iter().cloned());
                    ui.set_list("tools", labels);
                    ui.set("view", 1.0);
                    ui.focus("tools");
                    ui.set_text("status", &format!("tool for {}", row.split('\t').next().unwrap_or("")));
                }
            }
            ("tools", "activate") => {
                let Some(id) = self.picking else { return };
                let Ok(i) = usize::try_from(e.index) else { return };
                let tool: Option<String> = if i == 0 { None } else { self.tools.get(i - 1).cloned() };
                match games::set_tool_checked(&self.root, id, tool.as_deref(), self.check_steam) {
                    Ok(()) => {
                        self.games = rows(&self.root);
                        self.back(ui);
                        self.show(ui, &format!("{} now uses {}", id, tool.as_deref().unwrap_or("the Steam default")));
                    }
                    Err(err) => ui.set_text("status", &err),
                }
            }
            ("app", "options") => {
                let i = ui.list_selected("games");
                if let Some((id, row)) = i.and_then(|i| self.games.get(i)) {
                    let name = row.split('\t').next().unwrap_or("");
                    ui.set_text("oname", games::launch_options(&self.root).get(id).map(String::as_str).unwrap_or(""));
                    ui.set_text("otext", &format!("Launch options for {name} (empty clears):"));
                    self.editing = Some(*id);
                    ui.set("opts", 1.0);
                }
            }
            ("opts", "activate") if e.index == 0 => {
                let Some(id) = self.editing.take() else { return };
                let text = e.text.trim();
                let opts = if text.is_empty() { None } else { Some(text) };
                match games::set_launch_options_checked(&self.root, id, opts, self.check_steam) {
                    Ok(()) => {
                        self.games = rows(&self.root);
                        self.show(ui, &format!("{id}: launch options {}", if opts.is_some() { "saved" } else { "cleared" }));
                    }
                    Err(err) => ui.set_text("status", &err),
                }
            }
            ("opts", _) => self.editing = None,
            ("app", "installed") => {
                let used = games::mapping(&self.root);
                let mut rows: Vec<String> = Vec::new();
                for t in install::list_installed_with(&self.root.join("compatibilitytools.d"), true) {
                    let n = used.values().filter(|v| **v == t.tool).count();
                    rows.push(format!("{}\t{} · {} game(s)", t.name, human(t.size), n));
                }
                for t in games::valve_tools(&self.root) {
                    let n = used.values().filter(|v| **v == t).count();
                    rows.push(format!("{t}\tValve · {n} game(s)"));
                }
                ui.set_list("installed", rows);
                ui.set("view", 2.0);
                ui.focus("installed");
                ui.set_text("status", "compatibility tools (esc: back)");
                self.picking = None;
                self.viewing = true;
            }
            ("app", "back") if self.viewing => {
                self.viewing = false;
                self.back(ui);
                self.show(ui, "");
            }
            ("app", "back") if self.picking.is_some() => self.back(ui),
            ("app", "back" | "quit") => ui.quit = true,
            _ => {}
        }
    }

    fn back(&mut self, ui: &mut Ui) {
        self.picking = None;
        ui.set("view", 0.0);
        ui.focus("games");
    }
}

fn human(b: u64) -> String {
    match b {
        0..=1023 => format!("{b} B"),
        1024..=1048575 => format!("{:.1} KiB", b as f64 / 1024.0),
        1048576..=1073741823 => format!("{:.1} MiB", b as f64 / 1048576.0),
        _ => format!("{:.1} GiB", b as f64 / 1073741824.0),
    }
}

fn main() -> std::io::Result<()> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let Some(root) = steam::steam_roots(&home).into_iter().next() else {
        eprintln!("no Steam installation found");
        return Ok(());
    };
    let mut deck = Deck::new(root.clone(), true);
    let mut ui = Ui::from_spec(SPEC).expect("spec");
    deck.show(&mut ui, &format!("{} games in {}; Enter picks a tool", deck.games.len(), root.display()));
    ui.hotkey("ctrl-q", "quit");
    ui.hotkey("esc", "back");
    ui.hotkey("f2", "options");
    ui.hotkey("f3", "installed");
    let mut conn = wire::connect()?;
    let (reg, globals) = wl::registry(&mut conn)?;
    let mut raster = Raster::system(18.0, None).map_err(std::io::Error::other)?;
    let mut win = Window::open(&mut conn, reg, &globals, "games", "steamdecklauncher.games", ((raster.cw * 80) as u32, (raster.ch * 24) as u32))?;
    let mut seat = Seat::bind(&mut conn, reg, &globals, raster.cw, raster.ch)?;
    let follow = panel::Follow::start();
    panel::run(&mut conn, &mut win, &mut seat, &mut ui, &mut raster, follow.as_ref(), &mut |ui, e| deck.handle(ui, &e))?;
    win.close(&mut conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sdl-lz-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("steamapps")).unwrap();
        std::fs::create_dir_all(d.join("config")).unwrap();
        for (id, name) in [(570, "Dota 2"), (220, "Half-Life 2"), (1493710, "Proton Experimental")] {
            std::fs::write(d.join(format!("steamapps/appmanifest_{id}.acf")), format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n}}\n")).unwrap();
        }
        let map = |id: u32, tool: &str| format!("\t\t\t\t\t\"{id}\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"name\"\t\t\"{tool}\"\n\t\t\t\t\t}}\n");
        let cfg = format!("\"InstallConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{{\n{}{}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n", map(570, "GE-Proton9-1"), map(0, "proton_9"));
        std::fs::write(d.join("config/config.vdf"), cfg).unwrap();
        d
    }

    #[test]
    fn games_come_sorted_with_their_tool_or_the_default_and_tools_are_not_games() {
        let d = tree("rows");
        let r: Vec<String> = rows(&d).into_iter().map(|r| r.1).collect();
        assert_eq!(r, ["Dota 2\tGE-Proton9-1", "Half-Life 2\tproton_9"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_filter_narrows_the_list_and_the_shoulder_button_key_moves_focus() {
        let d = tree("filter");
        let mut ui = Ui::from_spec(SPEC).unwrap();
        ui.set_list("games", rows(&d).into_iter().map(|r| r.1).collect());
        lazyui::headless::run_script(&mut ui, "size 60 6").unwrap();
        lazyui::headless::run_script(&mut ui, "focus q\ntype half").unwrap();
        let s = lazyui::headless::snapshot(&mut ui, 60, 6);
        assert!(s.contains("Half-Life 2") && !s.contains("Dota 2"), "{s}");
        // R1 sends tab: the list gets the focus
        lazyui::headless::run_script(&mut ui, "key tab").unwrap();
        assert_eq!(ui.focused(), Some("games"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn enter_picks_a_tool_for_the_game_and_esc_goes_back() {
        let d = tree("pick");
        let t = d.join("compatibilitytools.d/GE-Proton10-1");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("compatibilitytool.vdf"), "\"compatibilitytools\"\n{\n\t\"compat_tools\"\n\t{\n\t\t\"GE-Proton10-1\"\n\t\t{\n\t\t\t\"from_oslist\"\t\"windows\"\n\t\t}\n\t}\n}\n").unwrap();
        let mut deck = Deck::new(d.clone(), false);
        let mut ui = Ui::from_spec(SPEC).unwrap();
        ui.hotkey("esc", "back");
        deck.show(&mut ui, "ready");
        let run = |ui: &mut Ui, deck: &mut Deck, script: &str| {
            lazyui::headless::run_script(ui, script).unwrap();
            for e in ui.take_events() {
                deck.handle(ui, &e);
            }
        };
        run(&mut ui, &mut deck, "size 60 8\nfocus games");
        run(&mut ui, &mut deck, "key enter");
        let s = lazyui::headless::snapshot(&mut ui, 60, 8);
        assert!(s.contains("(Steam default)") && s.contains("GE-Proton10-1") && s.contains("tool for Dota 2"), "{s}");
        lazyui::headless::run_script(&mut ui, "key esc").unwrap();
        let evs = ui.take_events();
        for e in &evs {
            deck.handle(&mut ui, e);
        }
        let s = lazyui::headless::snapshot(&mut ui, 60, 8);
        assert_eq!(ui.focused(), Some("games"));
        assert!(!s.contains("GE-Proton10-1"), "back on the games page: {s}");
        run(&mut ui, &mut deck, "key down\nkey enter");
        lazyui::headless::snapshot(&mut ui, 60, 8);
        run(&mut ui, &mut deck, "key down\nkey enter");
        let s = lazyui::headless::snapshot(&mut ui, 60, 8);
        assert!(s.contains("Half-Life 2\tGE-Proton10-1") || s.contains("Half-Life 2") && s.contains("GE-Proton10-1"), "{s}");
        assert_eq!(games::mapping(&d).get(&220).map(String::as_str), Some("GE-Proton10-1"));
        assert!(s.contains("now uses GE-Proton10-1"), "{s}");
        assert!(d.join("config/config.vdf.steamdecklauncher-bak").is_file(), "the old config was kept");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn f2_edits_the_launch_options_of_the_selected_game_and_empty_clears_them() {
        let d = tree("opts");
        let lc = d.join("userdata/1/config/localconfig.vdf");
        std::fs::create_dir_all(lc.parent().unwrap()).unwrap();
        std::fs::write(&lc, "\"UserLocalConfigStore\"\n{\n}\n").unwrap();
        let mut deck = Deck::new(d.clone(), false);
        let mut ui = Ui::from_spec(SPEC).unwrap();
        ui.hotkey("f2", "options");
        deck.show(&mut ui, "ready");
        let run = |ui: &mut Ui, deck: &mut Deck, script: &str| {
            lazyui::headless::run_script(ui, script).unwrap();
            for e in ui.take_events() {
                deck.handle(ui, &e);
            }
            lazyui::headless::snapshot(ui, 70, 10)
        };
        run(&mut ui, &mut deck, "size 70 10\nfocus games");
        let s = run(&mut ui, &mut deck, "key f2");
        assert!(s.contains("Launch options for Dota 2"), "{s}");
        run(&mut ui, &mut deck, "type PROTON_LOG=1 %command%");
        let s = run(&mut ui, &mut deck, "key enter");
        assert!(s.contains("launch options saved") && s.contains("GE-Proton9-1  PROTON_LOG=1 %command%"), "{s}");
        assert_eq!(games::launch_options(&d).get(&570).map(String::as_str), Some("PROTON_LOG=1 %command%"));
        let s = run(&mut ui, &mut deck, "key f2");
        assert!(s.contains("PROTON_LOG=1 %command%"), "the dialog starts with the current options: {s}");
        run(&mut ui, &mut deck, "key ctrl-a\nkey ctrl-k");
        let s = run(&mut ui, &mut deck, "key enter");
        assert!(s.contains("launch options cleared"), "{s}");
        assert!(games::launch_options(&d).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn f3_lists_the_installed_tools_with_size_and_how_many_games_use_each() {
        let d = tree("installed");
        let t = d.join("compatibilitytools.d/GE-Proton9-1");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("compatibilitytool.vdf"), "\"compatibilitytools\"\n{\n\t\"compat_tools\"\n\t{\n\t\t\"GE-Proton9-1\"\n\t\t{\n\t\t\t\"from_oslist\"\t\"windows\"\n\t\t}\n\t}\n}\n").unwrap();
        std::fs::write(t.join("blob"), vec![0u8; 2048]).unwrap();
        let mut deck = Deck::new(d.clone(), false);
        let mut ui = Ui::from_spec(SPEC).unwrap();
        ui.hotkey("f3", "installed");
        ui.hotkey("esc", "back");
        deck.show(&mut ui, "ready");
        lazyui::headless::run_script(&mut ui, "size 70 8\nfocus games\nkey f3").unwrap();
        for e in ui.take_events() {
            deck.handle(&mut ui, &e);
        }
        let s = lazyui::headless::snapshot(&mut ui, 70, 8);
        assert!(s.contains("GE-Proton9-1") && s.contains("1 game(s)") && s.contains("KiB"), "{s}");
        lazyui::headless::run_script(&mut ui, "key esc").unwrap();
        for e in ui.take_events() {
            deck.handle(&mut ui, &e);
        }
        let s = lazyui::headless::snapshot(&mut ui, 70, 8);
        assert!(s.contains("Dota 2") && ui.focused() == Some("games"), "{s}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
