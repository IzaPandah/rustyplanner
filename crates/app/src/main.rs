#![windows_subsystem = "windows"]
fn main() {
    if let Err(e) = planner_app::run() {
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("RustyPlanner").set_description(e.to_string()).show();
        std::process::exit(1);
    }
}
