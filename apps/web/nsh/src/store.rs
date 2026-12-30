use std::{collections::HashMap, sync::Mutex};

use app_core::RequestError;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use nsh_client::{
    LocalStore,
    preferences::appearance::{Asset, Slot},
};
use nsh_core::storage::Storage;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[cfg(target_arch = "wasm32")]
mod web_persist {
    use std::{cell::RefCell, rc::Rc};

    use wasm_bindgen::prelude::*;

    const STORAGE_PREFIX: &str = "nsh:io.github.giligili.web:";
    const IDB_NAME: &str = "giligili-nsh-web";
    const IDB_STORE: &str = "kv";

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = ["globalThis", "localStorage"], js_name = "getItem", catch)]
        fn ls_get_item(key: &str) -> Result<Option<String>, JsValue>;

        #[wasm_bindgen(js_namespace = ["globalThis", "localStorage"], js_name = "setItem", catch)]
        fn ls_set_item(key: &str, value: &str) -> Result<(), JsValue>;

        #[wasm_bindgen(js_namespace = ["globalThis", "localStorage"], js_name = "removeItem", catch)]
        fn ls_remove_item(key: &str) -> Result<(), JsValue>;

        #[wasm_bindgen(js_namespace = globalThis, js_name = "__giligiliIdbGet", catch)]
        fn idb_cache_get(key: &str) -> Result<Option<String>, JsValue>;

        #[wasm_bindgen(js_namespace = globalThis, js_name = "__giligiliIdbSet", catch)]
        fn idb_cache_set(key: &str, value: &str) -> Result<(), JsValue>;

        #[wasm_bindgen(js_namespace = globalThis, js_name = "__giligiliIdbDelete", catch)]
        fn idb_cache_delete(key: &str) -> Result<(), JsValue>;

        type JsIdbOpenRequest;
        type JsIdbDatabase;
        type JsIdbTransaction;
        type JsIdbObjectStore;
        type JsDomStringList;

        #[wasm_bindgen(js_namespace = ["globalThis", "indexedDB"], js_name = "open", catch)]
        fn idb_open(name: &str, version: u32) -> Result<JsIdbOpenRequest, JsValue>;

        #[wasm_bindgen(method, structural, getter, js_class = "IDBOpenDBRequest", catch)]
        fn result(this: &JsIdbOpenRequest) -> Result<JsIdbDatabase, JsValue>;

        #[wasm_bindgen(
            method,
            structural,
            setter,
            js_class = "IDBOpenDBRequest",
            js_name = "onupgradeneeded"
        )]
        fn set_onupgradeneeded(this: &JsIdbOpenRequest, cb: &JsValue);

        #[wasm_bindgen(
            method,
            structural,
            setter,
            js_class = "IDBOpenDBRequest",
            js_name = "onsuccess"
        )]
        fn set_onsuccess(this: &JsIdbOpenRequest, cb: &JsValue);

        #[wasm_bindgen(
            method,
            structural,
            setter,
            js_class = "IDBOpenDBRequest",
            js_name = "onerror"
        )]
        fn set_onerror(this: &JsIdbOpenRequest, cb: &JsValue);

        #[wasm_bindgen(
            method,
            structural,
            getter,
            js_class = "IDBDatabase",
            js_name = "objectStoreNames"
        )]
        fn object_store_names(this: &JsIdbDatabase) -> JsDomStringList;

        #[wasm_bindgen(method, structural, js_class = "DOMStringList")]
        fn contains(this: &JsDomStringList, name: &str) -> bool;

        #[wasm_bindgen(
            method,
            structural,
            js_class = "IDBDatabase",
            js_name = "createObjectStore",
            catch
        )]
        fn create_object_store(this: &JsIdbDatabase, name: &str) -> Result<JsValue, JsValue>;

        #[wasm_bindgen(method, structural, js_class = "IDBDatabase", catch)]
        fn transaction(
            this: &JsIdbDatabase,
            store: &str,
            mode: &str,
        ) -> Result<JsIdbTransaction, JsValue>;

        #[wasm_bindgen(method, structural, js_class = "IDBDatabase")]
        fn close(this: &JsIdbDatabase);

        #[wasm_bindgen(
            method,
            structural,
            js_class = "IDBTransaction",
            js_name = "objectStore",
            catch
        )]
        fn object_store(this: &JsIdbTransaction, name: &str) -> Result<JsIdbObjectStore, JsValue>;

        #[wasm_bindgen(method, structural, js_class = "IDBObjectStore", catch)]
        fn put(this: &JsIdbObjectStore, value: &str, key: &str) -> Result<JsValue, JsValue>;

        #[wasm_bindgen(method, structural, js_class = "IDBObjectStore", js_name = "delete", catch)]
        fn delete(this: &JsIdbObjectStore, key: &str) -> Result<JsValue, JsValue>;
    }

    fn prefixed(key: &str) -> String {
        if key.starts_with(STORAGE_PREFIX) {
            key.to_owned()
        } else {
            format!("{STORAGE_PREFIX}{key}")
        }
    }

    pub(super) fn get_local(key: &str) -> Option<String> {
        ls_get_item(&prefixed(key)).ok().flatten()
    }

    pub(super) fn set_local(key: &str, value: &str) {
        let _ = ls_set_item(&prefixed(key), value);
    }

    pub(super) fn remove_local(key: &str) {
        let _ = ls_remove_item(&prefixed(key));
    }

    type CallbackSlot = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

    fn with_idb(op: impl FnOnce(&JsIdbObjectStore) + 'static) {
        let Ok(req) = idb_open(IDB_NAME, 1) else {
            return;
        };
        let req_rc = Rc::new(req);
        let upgrade_slot: CallbackSlot = Rc::new(RefCell::new(None));
        let success_slot: CallbackSlot = Rc::new(RefCell::new(None));
        let error_slot: CallbackSlot = Rc::new(RefCell::new(None));
        let op_slot = Rc::new(RefCell::new(Some(op)));

        let req_up = req_rc.clone();
        let on_upgrade: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            if let Ok(db) = req_up.result()
                && !db.object_store_names().contains(IDB_STORE)
            {
                let _ = db.create_object_store(IDB_STORE);
            }
        });
        req_rc.set_onupgradeneeded(on_upgrade.as_ref());
        *upgrade_slot.borrow_mut() = Some(on_upgrade);

        let req_ok = req_rc.clone();
        let up_clear = upgrade_slot.clone();
        let ok_clear = success_slot.clone();
        let err_clear = error_slot.clone();
        let on_success: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            if let Ok(db) = req_ok.result() {
                if let Ok(tx) = db.transaction(IDB_STORE, "readwrite")
                    && let Ok(store) = tx.object_store(IDB_STORE)
                    && let Some(action) = op_slot.borrow_mut().take()
                {
                    action(&store);
                }
                db.close();
            }
            req_ok.set_onupgradeneeded(&JsValue::NULL);
            req_ok.set_onsuccess(&JsValue::NULL);
            req_ok.set_onerror(&JsValue::NULL);
            *up_clear.borrow_mut() = None;
            *err_clear.borrow_mut() = None;
            *ok_clear.borrow_mut() = None;
        });
        req_rc.set_onsuccess(on_success.as_ref());
        *success_slot.borrow_mut() = Some(on_success);

        let req_err = req_rc.clone();
        let up_clear = upgrade_slot;
        let ok_clear = success_slot;
        let err_clear = error_slot.clone();
        let on_error: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            req_err.set_onupgradeneeded(&JsValue::NULL);
            req_err.set_onsuccess(&JsValue::NULL);
            req_err.set_onerror(&JsValue::NULL);
            *up_clear.borrow_mut() = None;
            *ok_clear.borrow_mut() = None;
            *err_clear.borrow_mut() = None;
        });
        req_rc.set_onerror(on_error.as_ref());
        *error_slot.borrow_mut() = Some(on_error);
    }

    pub(super) fn get_idb_cache(key: &str) -> Option<String> {
        idb_cache_get(key).ok().flatten()
    }

    pub(super) fn set_idb_cache(key: &str, value: &str) {
        let _ = idb_cache_set(key, value);
    }

    pub(super) fn delete_idb_cache(key: &str) {
        let _ = idb_cache_delete(key);
    }

    pub(super) fn idb_put(key: String, value: String) {
        set_idb_cache(&key, &value);
        with_idb(move |store| {
            let _ = store.put(&value, &key);
        });
    }

    pub(super) fn idb_delete(key: String) {
        delete_idb_cache(&key);
        with_idb(move |store| {
            let _ = store.delete(&key);
        });
    }
}

pub struct BrowserLocalStore {
    scope: String,
    fallback: Mutex<FallbackCache>,
}

#[derive(Default)]
struct FallbackCache {
    settings: Option<Value>,
    assets: HashMap<String, Vec<u8>>,
    kv: HashMap<String, String>,
}

fn asset_error() -> RequestError {
    RequestError::Unavailable(String::from("无法读写浏览器本地外观资源，请重试。"))
}

fn asset_name(asset: Asset) -> &'static str {
    match asset {
        Asset::Font => "font",
        Asset::Wallpaper => "wallpaper",
    }
}

fn slot_name(slot: Slot) -> &'static str {
    match slot {
        Slot::First => "a",
        Slot::Second => "b",
    }
}

fn in_reactive_runtime() -> bool {
    nsh_core::element::try_os().is_some()
}

fn read_storage_item(key: &str) -> Option<String> {
    if in_reactive_runtime()
        && let Some(value) = Storage::get_item(key)
    {
        return Some(value);
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_persist::get_local(key).or_else(|| web_persist::get_idb_cache(key))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        None
    }
}

fn read_asset_item(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(value) = web_persist::get_idb_cache(key) {
            return Some(value);
        }
    }
    read_storage_item(key)
}

fn write_asset_to_idb(key: String, value: String) {
    if in_reactive_runtime() {
        Storage::remove_item(&key);
        #[cfg(target_arch = "wasm32")]
        web_persist::set_idb_cache(&key, &value);
        ui_nsh::host::post(
            "giligili.idbPut",
            json!({
                "key": key,
                "value": value,
            }),
        );
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_persist::remove_local(&key);
        web_persist::idb_put(key, value);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (key, value);
    }
}

fn write_storage_and_idb(key: String, value: String) {
    if in_reactive_runtime() {
        let _ = Storage::set_item(key.clone(), value.clone());
        #[cfg(target_arch = "wasm32")]
        web_persist::set_idb_cache(&key, &value);
        ui_nsh::host::post(
            "giligili.idbPut",
            json!({
                "key": key,
                "value": value,
            }),
        );
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_persist::set_local(&key, &value);
        web_persist::idb_put(key, value);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (key, value);
    }
}

fn remove_storage_and_idb(key: String) {
    if in_reactive_runtime() {
        Storage::remove_item(&key);
        #[cfg(target_arch = "wasm32")]
        web_persist::delete_idb_cache(&key);
        ui_nsh::host::post("giligili.idbDelete", json!({ "key": key }));
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_persist::remove_local(&key);
        web_persist::idb_delete(key);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
    }
}

impl BrowserLocalStore {
    pub fn new(scope: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            fallback: Mutex::new(FallbackCache::default()),
        }
    }

    fn key(&self, suffix: &str) -> String {
        format!("giligili:{}:{suffix}", self.scope)
    }

    fn asset_key(&self, asset: Asset, slot: Slot) -> String {
        self.key(&format!("asset:{}:{}", asset_name(asset), slot_name(slot)))
    }

    pub fn get_json<T: DeserializeOwned>(&self, suffix: &str) -> Option<T> {
        let storage_key = self.key(suffix);
        let raw = read_storage_item(&storage_key).or_else(|| {
            self.fallback
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .kv
                .get(&storage_key)
                .cloned()
        })?;
        serde_json::from_str(&raw).ok()
    }

    pub fn set_json<T: Serialize>(&self, suffix: &str, value: &T) {
        let Ok(encoded) = serde_json::to_string(value) else {
            return;
        };
        let storage_key = self.key(suffix);
        self.fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .kv
            .insert(storage_key.clone(), encoded.clone());
        write_storage_and_idb(storage_key, encoded);
    }
}

impl LocalStore for BrowserLocalStore {
    fn load_settings(&self) -> Result<Value, RequestError> {
        let settings_key = self.key("settings");
        if let Some(raw) = read_storage_item(&settings_key)
            && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
        {
            return Ok(parsed);
        }
        let guard = self.fallback.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard.settings.clone().unwrap_or(Value::Null))
    }

    fn save_settings(&self, value: &Value) -> Result<(), RequestError> {
        let encoded = serde_json::to_string(value)
            .map_err(|_| RequestError::Unavailable(String::from("无法编码本地设置。")))?;
        let settings_key = self.key("settings");
        self.fallback.lock().unwrap_or_else(|e| e.into_inner()).settings = Some(value.clone());
        write_storage_and_idb(settings_key, encoded);
        Ok(())
    }

    fn read_asset(&self, asset: Asset, slot: Slot) -> Result<Vec<u8>, RequestError> {
        let key = self.asset_key(asset, slot);
        if let Some(bytes) = self
            .fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .assets
            .get(&key)
            .cloned()
            && !bytes.is_empty()
            && bytes.len() <= asset.limit()
        {
            return Ok(bytes);
        }
        let b64 = read_asset_item(&key).ok_or_else(asset_error)?;
        let bytes = BASE64.decode(b64.trim()).map_err(|_| asset_error())?;
        if bytes.is_empty() || bytes.len() > asset.limit() {
            return Err(asset_error());
        }
        self.fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .assets
            .insert(key, bytes.clone());
        Ok(bytes)
    }

    fn save_asset(&self, asset: Asset, slot: Slot, bytes: &[u8]) -> Result<(), RequestError> {
        if bytes.is_empty() || bytes.len() > asset.limit() {
            return Err(asset_error());
        }
        let key = self.asset_key(asset, slot);
        let b64 = BASE64.encode(bytes);
        self.fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .assets
            .insert(key.clone(), bytes.to_vec());
        write_asset_to_idb(key, b64);
        Ok(())
    }

    fn remove_asset(&self, asset: Asset, slot: Slot) -> Result<(), RequestError> {
        let key = self.asset_key(asset, slot);
        self.fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .assets
            .remove(&key);
        remove_storage_and_idb(key);
        Ok(())
    }
}
