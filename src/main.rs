//! ext-monitors-switch: menu bar switch for external displays (macOS, Apple Silicon).
//! Copyright (c) 2026 alffcpu. Licensed under the MIT License, see LICENSE.

mod app;
mod cg;
mod display;
mod i18n;
mod state;
mod switch;

const USAGE: &str = "\
ext-monitors-switch [option]

  (no option)    run the menu bar app
  --list         list external displays
  --enable-all   turn every connected external display back on (recovery)
  --off ID       turn a display off (refused for the last active display)
  --on ID        turn a display on
  --version";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        // No CLI flag: the app itself. macOS may pass its own arguments
        // (-psn_..., -AppleLanguages (en), -NSDocumentRevisionsDebugMode YES).
        [] => {
            app::run();
            0
        }
        [first, ..] if ["-psn_", "-Apple", "-NS"].iter().any(|p| first.starts_with(p)) => {
            app::run();
            0
        }
        ["--list"] => list(),
        ["--enable-all"] => {
            let (ok, bad) = display::enable_all_present();
            println!("enabled: {ok}, failed: {bad}");
            i32::from(bad > 0)
        }
        [flag @ ("--on" | "--off"), id] => match id.parse::<u32>() {
            Ok(id) => set(id, *flag == "--on"),
            Err(_) => usage(),
        },
        ["--version" | "-V"] => {
            println!("ext-monitors-switch {}", env!("CARGO_PKG_VERSION"));
            0
        }
        ["--help" | "-h"] => {
            println!("{USAGE}");
            0
        }
        _ => usage(),
    };
    std::process::exit(code);
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    2
}

fn list() -> i32 {
    let mut model = display::Model::load();
    let list = model.externals(|_| None);
    if list.is_empty() {
        println!("no external displays");
    }
    for m in list {
        let i = model.ident_of(m.id);
        println!(
            "id={:<4} {:<3} vendor={} model={} serial={} virtual={} uuid={}",
            m.id,
            if m.enabled { "on" } else { "off" },
            i.vendor,
            i.model,
            i.serial,
            cg::is_virtual(m.id),
            if i.uuid.is_empty() { "-" } else { &i.uuid }
        );
    }
    if !cg::can_toggle() {
        println!("warning: CGSConfigureDisplayEnabled not found, toggling unavailable");
    }
    0
}

fn set(id: u32, on: bool) -> i32 {
    if cg::is_builtin(id) || !cg::is_present(id) {
        eprintln!("display {id}: not a connected external display");
        return 1;
    }
    let r = if on {
        cg::set_enabled(id, true).map_err(display::Error::from)
    } else if !display::Model::new(display::RealSys, Vec::new()).can_turn_off(id, &[]) {
        Err(display::Error::LastDisplay)
    } else {
        cg::set_enabled(id, false).map_err(display::Error::from)
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("display {id}: {e:?}");
            1
        }
    }
}
