#[macro_use]
mod logging;

mod app;
mod assembly;
mod entity;
mod entity_def;
mod exe;
mod problems;
mod functions;
mod assets;
mod blocks;
mod character;
mod config;
mod dimension;
mod game;
mod input;
mod keys;
mod loader;
mod menu;
mod mesh;
mod model;
mod physics;
mod player;
mod player_model;
mod preview;
mod render;
mod rules;
mod save;
mod schema;
mod stats;
mod settings;
mod settings_ui;
mod terrain;
mod ui;
mod world;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_groundwork;
#[cfg(test)]
mod tests_rules;
#[cfg(test)]
mod tests_assembly;
#[cfg(test)]
mod tests_modes;
#[cfg(test)]
mod tests_exe;
#[cfg(test)]
mod tests_camera;
#[cfg(test)]
mod tests_problems;
#[cfg(test)]
mod tests_health;
#[cfg(test)]
mod tests_entities;

use anyhow::Result;
use winit::event_loop::{ControlFlow, EventLoop};

fn run() -> Result<()> {
    let base = assets::Assets::find_base();
    logging::init(&base);
    log_info!("Phaneuron {} starting in {}", env!("CARGO_PKG_VERSION"), base.display());

    // `phaneuron --write-docs` regenerates docs/REFERENCE.md from the game's own tables and exits
    if std::env::args().any(|a| a == "--write-docs") {
        let path = base.join("docs").join("REFERENCE.md");
        std::fs::create_dir_all(base.join("docs"))?;
        std::fs::write(&path, schema::reference_markdown())?;
        println!("wrote {}", path.display());
        return Ok(());
    }

    let assets = assets::Assets::discover_in(base);
    let found = problems::scan(&assets);
    for p in &found {
        log_error!("{} ({})", p.what, p.path.display());
    }
    let cfg = config::Config::load(&assets)?;
    let (registry, atlas) = blocks::load(&assets, cfg.render.tile_size)?;
    let dimensions = dimension::load_all(&assets);
    let characters = character::load_all(&assets);
    log_info!(
        "loaded {} blocks, {} dimension(s), {} character(s); atlas {}x{}",
        registry.blocks.len() - 1,
        dimensions.len(),
        characters.len(),
        atlas.image.width(),
        atlas.image.height()
    );
    let saves = save::saves_dir(&assets.base);

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = app::App::new(assets, cfg, std::sync::Arc::new(registry), atlas, saves, dimensions, characters, found);
    event_loop.run_app(&mut app)?;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        log_error!("fatal: {e:#}");
        std::process::exit(1);
    }
}
