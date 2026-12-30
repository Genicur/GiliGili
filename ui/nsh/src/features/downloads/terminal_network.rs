use super::*;
use nsh_client::{NetworkKind, NetworkState};
use nsh_core::{element::host_call_with, host_channel::HostCallOptions};

impl Shell {
    pub(crate) fn observe_download_network(self) {
        if self.download_link.is_none() || self.caps.background_download {
            return;
        }
        let enabled = computed(move || self.preferences.with(|p| p.wifi_only_download));
        let observer = Task::new();
        let poll = Task::new();
        effect(move || {
            observer.cancel();
            poll.cancel();
            if !enabled.get() {
                return;
            }
            let mut updates = self.client.get().background_download_stream();
            observer.start(async move {
                self.refresh_download_network().await;
                let mut active = false;
                while let Some(progress) = updates.next_change().await {
                    let has_jobs = progress != nsh_client::island::Download::Idle;
                    if active == has_jobs {
                        continue;
                    }
                    active = has_jobs;
                    if active {
                        poll.start(async move {
                            loop {
                                timer(Duration::from_secs(10)).await;
                                self.refresh_download_network().await;
                            }
                        });
                    } else {
                        poll.cancel();
                    }
                }
            });
        });
    }

    pub(in crate::features) async fn refresh_download_network(self) {
        let Some(link) = self.download_link else {
            return;
        };
        let enabled = || self.preferences.with_untracked(|p| p.wifi_only_download);
        if !enabled() {
            return;
        }
        let options = HostCallOptions::default().timeout(Duration::from_secs(2));
        let reply = host_call_with("giligili.downloadNetwork", Value::Null, options).await;
        let kind = match reply.as_ref().ok().and_then(Value::as_str) {
            Some("cellular") => NetworkKind::Cellular,
            Some("wifi") => NetworkKind::Wifi,
            Some("wired") => NetworkKind::Wired,
            _ => NetworkKind::Unknown,
        };
        let state = NetworkState::new(kind, false);
        if !enabled() {
            return;
        }
        let client = self.client.get();
        let owner = client.clone();
        let result = client
            .write(move |_| {
                if let Some(queue) = owner.downloads() {
                    queue.set_network(state)?;
                }
                Ok(())
            })
            .await;
        match result {
            Ok(()) if link.get_untracked() != state => link.set(state),
            Ok(()) => {}
            Err(error) => log::warn!("download network: {}", error.diagnostic()),
        }
    }
}
