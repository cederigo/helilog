#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! HeliLog desktop binary entry point. See [`helilog_desktop`] for the library
//! modules (`config`, `db`, `import`, `state`, `ui`, `view`).

use helilog_desktop::{config, db, state, ui, view};
use rune::{App, AppSpec, ColorScheme, Titlebar, Tx};

use helilog_desktop::state::State;

fn main() {
    let config = config::Config::load();
    eprintln!(
        "HeliLog: data dir = {} (db = {})",
        config.data_dir.display(),
        config.db_path.display()
    );

    // Apply pending db migrations once at startup (idempotent). A failure here is
    // non-fatal: the dashboard surfaces its own error when it opens the db.
    match db::open(&config.db_path) {
        Ok(mut conn) => {
            // Any import still `running` belonged to a process that is now gone —
            // mark it stopped (not failed) so the user can hit **Resume**
            // on it.
            if let Err(err) = db::imports::mark_stale_running_stopped(&mut conn) {
                eprintln!("HeliLog: cannot sweep stale imports: {err}");
            }
            // One-time backfill of `edgetx:file:<name>:<size>` metadata keys for
            // pre-existing EdgeTX imports so USB pre-filtering works immediately.
            if let Err(err) = helilog_desktop::import::service::backfill_edgetx_file_metadata(
                &config,
                &mut conn,
            ) {
                eprintln!("HeliLog: cannot backfill EdgeTX file metadata: {err}");
            }
        }
        Err(err) => eprintln!("HeliLog: database setup failed: {err}"),
    }

    let mut spec = AppSpec::new("HeliLog", (1280.0, 780.0), || unreachable!(), view::view);
    spec.min_size = Some((960.0, 620.0));
    // Wire the latest-wins background request slots: `setup` attaches the waker to
    // every slot (each one needs its own) and keeps a copy for the import
    // pipelines' progress sink, `poll` drains finished answers each frame.
    spec.setup = Some(|s: &mut State, waker| {
        s.dashboard_latest.set_waker(waker.clone());
        s.dashboard_day_flights_latest.set_waker(waker.clone());
        s.flights_list_latest.set_waker(waker.clone());
        s.model_detail_latest.set_waker(waker.clone());
        s.model_rename_latest.set_waker(waker.clone());
        s.model_delete_latest.set_waker(waker.clone());
        s.model_photo_upload_latest.set_waker(waker.clone());
        s.model_photo_delete_latest.set_waker(waker.clone());
        s.flight_detail_latest.set_waker(waker.clone());
        s.flight_merge_latest.set_waker(waker.clone());
        s.flight_reassign_latest.set_waker(waker.clone());
        s.import_action.set_waker(waker.clone());
        s.import_delete.set_waker(waker.clone());
        s.import_history_latest.set_waker(waker.clone());
        s.import_rules_latest.set_waker(waker.clone());
        s.import_rule_remove_latest.set_waker(waker.clone());
        s.edgetx_scan_latest.set_waker(waker.clone());
        s.device_scans_latest.set_waker(waker.clone());
        s.set_waker(waker);
        s.start_device_watcher();
    });
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| state::poll(s, tx));

    // Native desktop feel: seamless custom window chrome (sidebar and canvas reach
    // the top edge), embedded square app icon for taskbar/Alt-Tab/Dock, and
    // immediate wheel/trackpad scrolling.
    if let Err(err) = rune::set_app_icon(ui::logo::APP_ICON_PNG) {
        eprintln!("HeliLog: cannot set app icon: {err}");
    }
    let initial_scheme = if ui::theme::palette_for_id(&config.theme).is_light() {
        ColorScheme::Light
    } else {
        ColorScheme::Dark
    };

    App::new(spec)
        .init(move || State::new(config))
        .titlebar(Titlebar::new(36.0).own_frame(true))
        .color_scheme(initial_scheme)
        .wheel_glide(false)
        .trackpad_momentum(false)
        .run();
}
