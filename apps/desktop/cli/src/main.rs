use giligili_cli::{Entry, dispatch, run_source_gui};

fn main() {
    if let Err(error) = dispatch(Entry::Source).and_then(|gui| gui.map_or(Ok(()), run_source_gui)) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
