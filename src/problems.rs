//! Content problems that stop the game from starting.
//!
//! Some mistakes in game files cannot be worked around (a reserved name), and the player should
//! not have to dig through `log.txt` to find them. The game then starts on a screen that names
//! each file, with a button that opens its folder and one that moves it out of the way.
//!
//! The first rule: an entity type may not be called `custom`, because `/clear custom <target>`
//! would then be ambiguous. (Tags are written `#tag` and instance ids have 12 characters, so
//! neither can be confused with it.)

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::assets::Assets;
use crate::input::Input;
use crate::ui::{col, col_a, Ui, GLYPH};

/// Words that no entity type may be called.
pub const RESERVED_ENTITY_NAMES: &[&str] = &["custom"];

#[derive(Clone, Debug)]
pub struct Problem {
    /// The offending file.
    pub path: PathBuf,
    /// What is wrong with it.
    pub what: String,
    /// Can the game move it away? Only files of mods; the base game is never touched.
    pub removable: bool,
}

/// Find every problem in the installed content. Empty means the game can start.
pub fn scan(assets: &Assets) -> Vec<Problem> {
    let base_dir = assets.roots().first().map(|r| r.dir.clone());
    let mut out = Vec::new();
    for def in assets.list_defs("entities", "toml") {
        if RESERVED_ENTITY_NAMES.iter().any(|r| def.name.eq_ignore_ascii_case(r)) {
            let removable = base_dir.as_ref().is_none_or(|b| !def.path.starts_with(b));
            out.push(Problem {
                path: fs::canonicalize(&def.path).unwrap_or_else(|_| def.path.clone()),
                what: format!("An entity cannot be called '{}': the word is reserved (`/clear {}` needs it).", def.name, def.name),
                removable,
            });
        }
    }
    out
}

/// Move the file into `<game folder>/removed/` (it is not erased) and return where it went.
pub fn remove(problem: &Problem, base: &Path) -> Result<PathBuf> {
    let dir = base.join("removed");
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    // name it after the mod folder it came from, so two mods do not collide
    let owner = problem
        .path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "mod".into());
    let file = problem.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "entity.toml".into());
    let mut dest = dir.join(format!("{owner}__{file}"));
    let mut n = 2;
    while dest.exists() {
        dest = dir.join(format!("{owner}__{n}__{file}"));
        n += 1;
    }
    if fs::rename(&problem.path, &dest).is_err() {
        // another drive: copy, then delete
        fs::copy(&problem.path, &dest).with_context(|| format!("cannot copy {}", problem.path.display()))?;
        fs::remove_file(&problem.path).with_context(|| format!("cannot remove {}", problem.path.display()))?;
    }
    Ok(dest)
}

/// Open the file manager on the file (selected where the system can do that).
pub fn reveal(path: &Path) {
    let spawned = {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn()
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open").arg("-R").arg(path).spawn()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            // there is no portable "select this file"; open the folder that holds it
            std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn()
        }
    };
    if let Err(e) = spawned {
        log_error!("cannot open the file manager for {}: {e}", path.display());
    }
}

pub enum Outcome {
    Stay,
    /// Nothing is wrong any more: go on to the main menu.
    Continue,
    Quit,
}

pub struct ProblemScreen {
    problems: Vec<Problem>,
    /// Waiting for the answer to "really remove this file?".
    confirm: Option<usize>,
    notice: Option<String>,
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_inclusive(['/', '\\', ' ']) {
        if cur.chars().count() + word.chars().count() > width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

impl ProblemScreen {
    pub fn new(problems: Vec<Problem>) -> ProblemScreen {
        ProblemScreen { problems, confirm: None, notice: None }
    }

    /// Answer the confirmation (also used by the buttons). Returns what happened, for the notice.
    pub fn answer(&mut self, yes: bool, base: &Path) -> Option<String> {
        let i = self.confirm.take()?;
        if !yes {
            return None;
        }
        let problem = self.problems.get(i)?.clone();
        Some(match remove(&problem, base) {
            Ok(dest) => {
                self.problems.retain(|p| p.path.exists());
                format!("Moved to {}", dest.display())
            }
            Err(e) => format!("Could not remove it: {e:#}"),
        })
    }

    pub fn ask_to_remove(&mut self, index: usize) {
        if self.problems.get(index).is_some_and(|p| p.removable) {
            self.confirm = Some(index);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, input: &Input, base: &Path) -> Outcome {
        if self.problems.is_empty() {
            return Outcome::Continue;
        }
        let pw = (ui.w - 24.0).min(600.0);
        let px = (ui.w - pw) / 2.0;
        let chars = ((pw - 20.0) / GLYPH) as usize;
        let mut y = 14.0;
        ui.dl.text_centered(ui.w / 2.0, y, 2.0, "The game cannot start", col(0xff9a8f));
        y += 2.0 * GLYPH + 8.0;
        ui.dl.text_centered(ui.w / 2.0, y, 1.0, "Fix the files below (or move them away), then the game goes on.", col(0xdcebff));
        y += GLYPH + 10.0;

        let mut want_quit = false;
        let mut remove_index = None;
        let mut reveal_path = None;
        let shown = self.problems.len().min(3);
        let dialog_open = self.confirm.is_some();
        for (i, p) in self.problems.iter().take(shown).enumerate() {
            let what = wrap(&p.what, chars);
            let path = wrap(&p.path.display().to_string(), chars);
            let h = 8.0 + (what.len() + path.len()) as f32 * (GLYPH + 3.0) + 6.0 + 24.0 + 8.0;
            ui.dl.panel(px, y, pw, h, col_a(0x0e1117, 0.95), col(0x0b0d12));
            let mut ty = y + 8.0;
            for l in &what {
                ui.dl.text(px + 10.0, ty, 1.0, l, col(0xffffff));
                ty += GLYPH + 3.0;
            }
            for l in &path {
                ui.dl.text(px + 10.0, ty, 1.0, l, col(0xffe9a8));
                ty += GLYPH + 3.0;
            }
            ty += 6.0;
            // while the confirmation is open, the buttons below it do not react
            let before = ui.click;
            if dialog_open {
                ui.click = false;
            }
            if ui.button(px + 10.0, ty, 150.0, 22.0, "Go to file") {
                reveal_path = Some(p.path.clone());
            }
            if p.removable {
                if ui.button(px + 170.0, ty, 220.0, 22.0, "Remove entity from mods") {
                    remove_index = Some(i);
                }
            } else {
                ui.dl.text(px + 170.0, ty + 7.0, 1.0, "Part of the base game: it cannot be removed here.", col(0x8f9bb3));
            }
            ui.click = before;
            y += h + 6.0;
        }
        if self.problems.len() > shown {
            ui.dl.text(px + 4.0, y, 1.0, &format!("... and {} more", self.problems.len() - shown), col(0x8f9bb3));
            y += GLYPH + 6.0;
        }
        if let Some(n) = &self.notice {
            for l in wrap(n, chars) {
                ui.dl.text(px + 4.0, y, 1.0, &l, col(0xb8f0b0));
                y += GLYPH + 3.0;
            }
            y += 4.0;
        }
        let before = ui.click;
        if dialog_open {
            ui.click = false;
        }
        if ui.button(px, y + 4.0, 120.0, 22.0, "Quit") {
            want_quit = true;
        }
        ui.click = before;

        if let Some(path) = reveal_path {
            reveal(&path);
        }
        if let Some(i) = remove_index {
            self.ask_to_remove(i);
        }

        // the confirmation sits on top and must be answered
        if let Some(i) = self.confirm {
            let name = self.problems[i].path.display().to_string();
            let lines = wrap(&format!("Really remove {name}?"), 56);
            let extra = "It is moved into the 'removed' folder next to the game, not erased.";
            let (dw, dh) = (400.0_f32.min(ui.w - 20.0), 40.0 + (lines.len() as f32 + 2.0) * (GLYPH + 3.0) + 30.0);
            let (dx, dy) = ((ui.w - dw) / 2.0, (ui.h - dh) / 2.0);
            ui.dl.panel(dx - 4.0, dy - 4.0, dw + 8.0, dh + 8.0, col_a(0x000000, 0.7), col(0x000000));
            ui.dl.panel(dx, dy, dw, dh, col_a(0x161922, 0.98), col(0xffe9a8));
            let mut ty = dy + 10.0;
            ui.dl.text(dx + 10.0, ty, 1.0, "Remove entity from mods", col(0xff9a8f));
            ty += GLYPH + 8.0;
            for l in &lines {
                ui.dl.text(dx + 10.0, ty, 1.0, l, col(0xffffff));
                ty += GLYPH + 3.0;
            }
            for l in wrap(extra, ((dw - 20.0) / GLYPH) as usize) {
                ui.dl.text(dx + 10.0, ty, 1.0, &l, col(0x8f9bb3));
                ty += GLYPH + 3.0;
            }
            let bw = (dw - 30.0) / 2.0;
            if ui.button(dx + 10.0, dy + dh - 30.0, bw, 22.0, "Yes, remove it") {
                self.notice = self.answer(true, base);
            } else if ui.button(dx + 20.0 + bw, dy + dh - 30.0, bw, 22.0, "Cancel") || input.escape {
                self.answer(false, base);
            }
        }

        if want_quit {
            return Outcome::Quit;
        }
        if self.problems.is_empty() {
            return Outcome::Continue;
        }
        Outcome::Stay
    }
}
