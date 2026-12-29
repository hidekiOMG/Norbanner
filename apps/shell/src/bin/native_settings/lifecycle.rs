//! Shared identity-aware lifecycle semantics from the stable Settings, no force kill.
use std::{io,env,path::{Path,PathBuf},process::Command,time::{Duration,Instant}};
use norbanner_shell::shell_link;
/// The shell is installed next to this app.
fn shell_exe() -> io::Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name("norbanner.exe"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellState {
    Running,
    Stopped,
    Busy,
    Other,
}

fn classify_shell(window_matches: Option<bool>, process_exists: bool) -> ShellState {
    match window_matches {
        Some(true) => ShellState::Running,
        Some(false) => ShellState::Other,
        None if process_exists => ShellState::Busy,
        None => ShellState::Stopped,
    }
}

fn belongs_to(shell: &Path, observed: &Path) -> bool {
    shell.to_string_lossy().trim_start_matches(r"\\?\")
        .eq_ignore_ascii_case(observed.to_string_lossy().trim_start_matches(r"\\?\"))
}

fn shell_state(shell: &Path) -> ShellState {
    let window_matches = shell_link::window().map(|hwnd| {
        shell_link::window_executable(hwnd).is_some_and(|path| belongs_to(shell, &path))
    });
    let process_exists = window_matches.is_none() && shell_link::is_executable_running(shell);
    classify_shell(window_matches, process_exists)
}


pub fn status()->ShellState {shell_exe().ok().map(|path|shell_state(&path)).unwrap_or(ShellState::Other)}
pub fn toggle()->Result<(),String>{
 let shell=shell_exe().map_err(|e|e.to_string())?;
 let running=match shell_state(&shell){ShellState::Running=>false,ShellState::Stopped=>true,_=>return Err("Mewon's is busy or another copy is open".into())};
         let before = shell_state(&shell);
        let desired = if running { ShellState::Running } else { ShellState::Stopped };
        if before == desired {
            return Ok(());
        }
        match (running, before) {
            (true, ShellState::Stopped) => {
                let config = norbanner_config::default_path();
                if !config.is_file() || !shell.is_file() {
                    return Err("The matching portable executable or configuration is missing.".into());
                }
                Command::new(&shell).env("NORBANNER_CONFIG", config)
                    .spawn().map_err(|e| e.to_string())?;
            }
            (false, ShellState::Running) => {
                let hwnd = shell_link::window().ok_or("Shell already closed.")?;
                let same = shell_link::window_executable(hwnd)
                    .is_some_and(|path| belongs_to(&shell, &path));
                if !same {
                    return Err("Could not request a graceful exit from this copy of Mewon's.".into());
                }
                // The verified guard can finish an intentional exit even if
                // the UI was too busy to acknowledge the close message.
                if shell_link::send_to(hwnd, "exit") != Some(1)
                    && !shell_link::signal_window_farewell(hwnd)
                {
                    return Err("Could not request a graceful exit from this copy of Mewon's.".into());
                }
            }
            (_, ShellState::Other) => return Err("Another copy of Mewon's is running.".into()),
            _ => return Err("Mewon's is starting or closing. Try again in a moment.".into()),
        }
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let state = shell_state(&shell);
            if state == desired {
                return Ok(());
            }
            if state == ShellState::Other || Instant::now() >= until {
                return Err("Mewon's did not reach the requested state. Check again.".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }

}
