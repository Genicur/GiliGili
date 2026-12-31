use nsh_engine::HostCall;
use serde_json::Value;
use std::sync::Mutex;

static EXPORT: Mutex<Option<HostCall>> = Mutex::new(None);

pub(super) fn export(parent: usize, mut call: HostCall) {
    let (filename, data) = match call.take_data() {
        Value::String(text) => ("giligili-mobile-settings.json".to_owned(), text),
        Value::Object(mut document) => {
            let (Some(Value::String(name)), Some(Value::String(text))) =
                (document.remove("filename"), document.remove("text"))
            else {
                return call.reject("Invalid document");
            };
            if name.contains(['/', '\\'])
                || ![".srt", ".vtt", ".json"]
                    .iter()
                    .any(|ext| name.ends_with(ext))
            {
                return call.reject("Invalid subtitle filename");
            }
            (name, text)
        }
        _ => return call.reject("Invalid document"),
    };
    {
        let mut pending = EXPORT.lock().unwrap_or_else(|e| e.into_inner());
        if pending.is_some() {
            return call.reject("Document picker in use");
        }
        *pending = Some(call);
    }
    unsafe extern "C" {
        fn giligili_export_document(
            parent: usize,
            bytes: *const u8,
            length: usize,
            name: *const u8,
            name_length: usize,
        );
    }
    unsafe {
        giligili_export_document(
            parent,
            data.as_ptr(),
            data.len(),
            filename.as_ptr(),
            filename.len(),
        )
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn giligili_export_result(result: i32) {
    let call = EXPORT.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(call) = call {
        match result {
            0 | 1 => call.resolve(Value::Bool(result == 1)),
            _ => call.reject("Cannot export document"),
        }
    }
}
