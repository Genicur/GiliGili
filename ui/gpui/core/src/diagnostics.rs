use std::{panic, sync::Arc};

use app_core::backup::LocalData;

use crate::preferences::Settings;

pub fn install_panic_hook(local: Arc<dyn LocalData<Settings>>) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let location = info.location().map_or_else(String::new, ToString::to_string);
        local.record_error("程序异常退出", &location);
        previous(info);
    }));
}

#[cfg(target_os = "linux")]
pub fn install_input_method_log(
    local: Arc<dyn LocalData<Settings>>,
    executor: &gpui::BackgroundExecutor,
) {
    struct InputMethodLog(async_channel::Sender<String>);

    impl log::Log for InputMethodLog {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.level() <= log::Level::Warn && metadata.target() == "gpui_platform_linux::xim"
        }

        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                let _ = self.0.try_send(record.args().to_string());
            }
        }

        fn flush(&self) {}
    }

    let (sender, receiver) = async_channel::bounded(16);
    if log::set_boxed_logger(Box::new(InputMethodLog(sender))).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
        executor
            .spawn(async move {
                while let Ok(detail) = receiver.recv().await {
                    local.record_error("X11 输入法异常", &detail);
                }
            })
            .detach();
    }
}
