use super::*;
use app_core::{links::VideoLink, network::ReadScope};
use futures_util::{
    FutureExt, StreamExt,
    future::{LocalBoxFuture, Shared},
    stream,
};
use media_core::playback::PreloadBudget;
use nsh_client::{NetworkState, catalog::PreparedUpload, playback::StreamOptions};
use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

type Read<T> = Shared<LocalBoxFuture<'static, Result<T, RequestError>>>;

#[derive(Clone)]
struct Entry {
    id: u64,
    link: VideoLink,
    scope: Rc<ReadScope>,
    info: Read<Option<PreparedUpload>>,
    streams: Option<Read<()>>,
    claimed: Rc<Cell<bool>>,
    started: Arc<AtomicBool>,
}

fn same_part(a: &VideoLink, b: &VideoLink) -> bool {
    a.id == b.id
        && a.part.unwrap_or(std::num::NonZeroU32::MIN)
            == b.part.unwrap_or(std::num::NonZeroU32::MIN)
}

impl Entry {
    fn new(client: Client, link: VideoLink) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let scope = Rc::new(ReadScope::default());
        let request = scope.clone();
        let target = link.clone();
        let started = Arc::new(AtomicBool::new(false));
        let worker = started.clone();
        let info = async move {
            client
                .prefetch(&request, move |app| {
                    if worker.swap(true, Ordering::Relaxed) {
                        return Ok(None);
                    }
                    PreparedUpload::fetch(app, &target)
                })
                .await
        }
        .boxed_local()
        .shared();
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            link,
            scope,
            info,
            started,
            streams: None,
            claimed: Rc::new(Cell::new(false)),
        }
    }

    fn ready(&self) -> Option<PreparedUpload> {
        self.info
            .peek()?
            .as_ref()
            .ok()?
            .as_ref()
            .filter(|item| item.matches(&self.link))
            .cloned()
    }

    fn pending(&self) -> bool {
        self.info.peek().is_none() || self.streams.as_ref().is_some_and(|s| s.peek().is_none())
    }

    fn prepare(&mut self, client: Client, policy: &Policy, budget: Option<PreloadBudget>) {
        let net = policy.network;
        let Some(budget) = budget else { return };
        if !net.allows_media_preload() || self.streams.is_some() {
            return;
        }
        let media = policy.media.clone();
        let info = self.info.clone();
        let scope = self.scope.clone();
        let claimed = self.claimed.clone();
        let id = self.id;
        let context = scope.context(Priority::Background);
        let work = async move {
            let Some(item) = info.await? else {
                return Ok(());
            };
            if claimed.get() || context.cancelled() || client.network() != net {
                return Ok(());
            }
            let plan = client
                .prefetch(&scope, move |app| item.prepare(app, media))
                .await?;
            if let Some(plan) = plan
                && !claimed.get()
                && !context.cancelled()
                && client.network() == net
            {
                post(json!({
                    "ticket": id, "media": plan, "budget": budget,
                    "userAgent": client.user_agent()
                }));
            }
            Ok(())
        };
        self.streams = Some(work.boxed_local().shared());
    }

    fn stop_streams(&mut self) {
        if self.streams.take().is_some_and(|s| s.peek().is_none()) && self.info.peek().is_some() {
            self.scope.cancel();
            self.scope = Rc::new(ReadScope::default());
        }
    }

    fn suspend(&mut self) -> bool {
        if self.info.peek().is_none() {
            self.scope.cancel();
            return false;
        }
        self.stop_streams();
        true
    }

    async fn run(self) -> Result<(), RequestError> {
        if let Some(work) = self.streams {
            work.await
        } else {
            self.info.await.map(|_| ())
        }
    }
}

fn post(value: Value) {
    if matches!(try_os(), Some(Os::Android | Os::Ios)) {
        crate::host::post(crate::host::PRELOAD_MEDIA, value);
    }
}

pub(in crate::features) struct Handoff {
    entry: Entry,
}

impl Handoff {
    pub(in crate::features) async fn finish(self) -> Option<PreparedUpload> {
        let entry = self.entry;
        if entry.info.peek().is_none() {
            if !entry.started.swap(true, Ordering::Relaxed) {
                entry.scope.cancel();
                return None;
            }
            return entry
                .info
                .await
                .ok()
                .flatten()
                .filter(|item| item.matches(&entry.link));
        }
        let ready = entry.ready();
        if let Some(work) = entry.streams.filter(|work| work.peek().is_none()) {
            spawn(async move {
                let _ = work.await;
            });
        }
        ready
    }
}

#[derive(Clone, PartialEq)]
struct Policy {
    network: NetworkState,
    media: Option<StreamOptions>,
    identity: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Preload {
    jobs: Stored<Vec<Entry>>,
    batch: Task,
    touch: Task,
    pressed: Stored<Option<(u64, bool)>>,
    policy: Stored<Option<Policy>>,
    pub(super) shelves: [Signal<Vec<VideoLink>>; 5],
    pub(super) scroll: Signal<f32>,
}

impl Preload {
    pub(super) fn new() -> Self {
        Self {
            jobs: stored(Vec::new()),
            batch: Task::new(),
            touch: Task::new(),
            pressed: stored(None),
            policy: stored(None),
            shelves: std::array::from_fn(|_| signal(Vec::new())),
            scroll: signal(0.),
        }
    }

    fn clear(self) {
        self.batch.cancel();
        self.touch.cancel();
        self.pressed.replace(None);
        self.jobs.with(|jobs| {
            for job in jobs.drain(..) {
                job.scope.cancel();
            }
        });
        post(json!({"clear": true}));
    }

    fn cancel_press(self) {
        let Some((ticket, extra)) = self.pressed.replace(None) else {
            return;
        };
        self.touch.cancel();
        self.jobs.with(|jobs| {
            jobs.retain_mut(|entry| {
                if entry.id != ticket {
                    return true;
                }
                entry.scope.set_interactive(false);
                !extra || entry.suspend()
            })
        });
        post(json!({"promote": 0}));
        if extra {
            post(json!({"cancel": ticket}));
        }
    }

    fn take(self, link: &VideoLink) -> Option<Entry> {
        self.jobs.with(|jobs| {
            let at = jobs.iter().position(|e| same_part(link, &e.link))?;
            Some(jobs.swap_remove(at))
        })
    }

    fn schedule(
        self,
        shell: Shell,
        link: VideoLink,
        policy: &Policy,
        budget: Option<PreloadBudget>,
    ) -> Entry {
        let mut entry = self
            .take(&link)
            .filter(|e| e.info.peek().is_none() || e.ready().is_some())
            .unwrap_or_else(|| Entry::new(shell.client.get(), link));
        entry.prepare(shell.client.get(), policy, budget);
        self.jobs.with(|jobs| jobs.push(entry.clone()));
        entry
    }
}

impl Browser {
    pub(in crate::features) fn take_upload(self, target: &Target) -> Option<PreparedUpload> {
        let Target::Online(link) = target else {
            return None;
        };
        self.preload.take(link)?.ready()
    }

    pub(in crate::features) fn claim_upload(
        self,
        link: &VideoLink,
    ) -> (Option<PreparedUpload>, Option<Handoff>) {
        let preload = self.preload;
        let job = preload.take(link);
        let ticket = job.as_ref().map(|e| e.id);
        if preload.policy.with(|policy| policy.is_some()) {
            post(json!({"keep": ticket.unwrap_or_default()}));
        }
        let ready = job.as_ref().and_then(Entry::ready);
        let pending = job.filter(Entry::pending).map(|entry| {
            entry.scope.promote(Priority::Playback);
            entry.claimed.set(true);
            Handoff { entry }
        });
        log::info!(target: "ui_nsh::features::feed", "preload open ticket={} detail={} streams={} pending={}",
            ticket.unwrap_or_default(), ready.is_some(), ready.as_ref().is_some_and(PreparedUpload::streams_ready), pending.is_some());
        (ready, pending)
    }

    pub(super) fn bind_preload(
        self,
        view: View,
        target: impl Fn() -> Option<VideoLink> + 'static,
    ) -> View {
        if self.shell.family != UiFamily::Phone || crate::terminal() {
            return view;
        }
        view.on_press_down(move || {
            if let Some(link) = target() {
                self.prioritize(link);
            }
        })
        .on_press_up(move || self.release_priority())
    }

    fn prioritize(self, link: VideoLink) {
        let p = self.preload;
        let Some(policy) = p.policy.get() else { return };
        if self.covered() || self.shell.web.visible() || !self.shell.policy_untracked().is_phone() {
            return;
        }
        p.cancel_press();
        let extra = !p.jobs.with(|jobs| {
            jobs.iter()
                .any(|e| same_part(&link, &e.link) && e.streams.is_some())
        });
        let entry = p.schedule(self.shell, link, &policy, PreloadBudget::ranked(0));
        entry.scope.set_interactive(true);
        p.pressed.replace(Some((entry.id, extra)));
        post(json!({"promote": entry.id}));
        p.touch.start(async move {
            let _ = entry.run().await;
        });
    }

    fn release_priority(self) {
        let p = self.preload;
        if let Some((ticket, _)) = p.pressed.get() {
            p.touch.start(async move {
                next_frame().await;
                if !self.detail.is_open_untracked()
                    && p.pressed.get().is_some_and(|(id, _)| id == ticket)
                {
                    p.cancel_press();
                }
            });
        }
    }

    fn preload_policy(self) -> Option<Policy> {
        if lifecycle() != Lifecycle::Active
            || !self.shell.preferences.with(|prefs| prefs.remember())
        {
            return None;
        }
        let enabled = self.route.with(|route| match route {
            Browse::Mine => self.shell.policy().is_phone(),
            Browse::Home(_)
            | Browse::Search(_)
            | Browse::Channel(_)
            | Browse::Creator(_)
            | Browse::History(_)
            | Browse::Library(..) => true,
            _ => false,
        });
        let network = crate::preload_network(network()).filter(|_| enabled)?;
        let media = self
            .shell
            .preferences
            .with(|p| p.preload_options(&self.shell.codecs.get(), network))
            .filter(|_| !self.shell.tv || try_os() == Some(Os::Android));
        Some(Policy {
            network,
            media,
            identity: self.shell.identity_epoch.get(),
        })
    }

    pub(super) fn observe_preload(self) {
        let p = self.preload;
        let initial = stored(true);
        let covered =
            computed(move || self.detail.is_open() || self.covered() || self.shell.web.visible());
        let policy = computed(move || self.preload_policy());
        effect(move || {
            p.batch.cancel();
            let next = policy.get();
            if p.policy.replace(next.clone()) != next {
                initial.replace(true);
                p.clear();
            }
            let Some(policy) = next else { return };
            let net = policy.network;
            if covered.get() {
                let selected = self.detail.current_target_untracked();
                p.touch.cancel();
                p.pressed.replace(None);
                p.jobs.with(|jobs| jobs.retain_mut(|entry| {
                    if matches!(&selected, Some(Target::Online(link)) if same_part(link, &entry.link)) {
                        return true;
                    }
                    entry.suspend()
                }));
                if !matches!(selected, Some(Target::Online(_))) {
                    post(json!({"clear": false}));
                }
                return;
            }
            let phone = self.shell.policy().is_phone();
            let (links, media_count) = self.preload_candidates(net, phone);
            p.retain_visible(&links, media_count);
            if links.is_empty() {
                initial.replace(true);
                return;
            }
            let immediate = initial.replace(false) && net.allows_media_preload();
            let count = links.len();
            let items = links
                .into_iter()
                .enumerate()
                .map(|(index, link)| {
                    let budget = if index >= media_count || !net.allows_media_preload() {
                        None
                    } else if phone {
                        PreloadBudget::ranked(index)
                    } else {
                        Some(PreloadBudget::visible(count))
                    };
                    (link, budget)
                })
                .collect();
            p.start(self.shell, policy, items, immediate);
        });
    }

    fn preload_candidates(self, net: NetworkState, phone: bool) -> (Vec<VideoLink>, usize) {
        if self.route.with(|r| matches!(r, Browse::Mine)) {
            let mut seen = HashSet::new();
            let limit = if net.allows_media_preload() {
                PreloadBudget::MAX_VISIBLE
            } else {
                2
            };
            let links = self
                .preload
                .shelves
                .iter()
                .flat_map(|s| s.get())
                .filter(|l| {
                    seen.insert((l.id.clone(), l.part.unwrap_or(std::num::NonZeroU32::MIN)))
                })
                .take(limit)
                .collect();
            return (links, PreloadBudget::MAX_RANKED);
        }
        self.revision.get();
        let focus = if self.shell.tv {
            let Focus::Card(index) = self.focus.get() else {
                return (Vec::new(), 0);
            };
            Some(index)
        } else {
            None
        };
        let Some((first, last)) = self.visible.get() else {
            return (Vec::new(), 0);
        };
        let mut links = self.rows.with(|rows| {
            visible_uploads(&rows.items, first, last, focus, net.allows_media_preload())
        });
        let media_count = if phone {
            let layout = self.geometry.get();
            rank(&mut links, first == 0 && layout.featured, layout.columns)
        } else {
            links.len()
        };
        (links, media_count)
    }
}

impl Preload {
    fn retain_visible(self, links: &[VideoLink], media_count: usize) {
        let pressed = self.pressed.get().map(|(id, _)| id);
        let tickets = self.jobs.with(|jobs| {
            let mut tickets = Vec::new();
            jobs.retain_mut(|entry| {
                let Some(index) = links.iter().position(|l| same_part(l, &entry.link)) else {
                    entry.scope.cancel();
                    return false;
                };
                if index < media_count || pressed == Some(entry.id) {
                    tickets.push(entry.id);
                } else {
                    entry.stop_streams();
                }
                true
            });
            tickets
        });
        post(json!({"retain": tickets}));
    }

    fn start(
        self,
        shell: Shell,
        policy: Policy,
        items: Vec<(VideoLink, Option<PreloadBudget>)>,
        immediate: bool,
    ) {
        self.batch.start(async move {
            if !immediate {
                timer(Duration::from_millis(150)).await;
            }
            let unmetered = policy.network.allows_media_preload();
            for pass in 0..if unmetered { 2 } else { 1 } {
                let mut work = stream::iter(items.iter().cloned())
                    .map(|(link, budget)| self.schedule(shell, link, &policy, budget).run())
                    .buffer_unordered(if unmetered { 3 } else { 2 });
                while let Some(result) = work.next().await {
                    if matches!(
                        result,
                        Err(RequestError::Cooldown { .. } | RequestError::RiskControl)
                    ) {
                        return;
                    }
                }
                let ttl = self.jobs.with(|jobs| {
                    let remaining = jobs.iter().filter_map(Entry::ready).map(|e| e.remaining());
                    if pass == 0 && unmetered {
                        remaining.min()
                    } else {
                        remaining.max()
                    }
                });
                let Some(ttl) = ttl else { return };
                timer(ttl).await;
                self.jobs.with(Vec::clear);
            }
        });
    }
}

fn rank(links: &mut [VideoLink], featured: bool, columns: usize) -> usize {
    let count = links.len();
    let lead = usize::from(featured && count > 0);
    let columns = columns.max(1);
    let rows = (count - lead).div_ceil(columns);
    let mut order: Vec<_> = links.iter().cloned().enumerate().collect();
    order.sort_by_key(|(i, _)| {
        if *i < lead {
            return 0;
        }
        let row = (i - lead) / columns;
        (2 * row).abs_diff(rows - 1) + 1
    });
    for (slot, (_, link)) in links.iter_mut().zip(order) {
        *slot = link;
    }
    let middle = if rows >= 3 {
        lead + (rows - 2) * columns
    } else {
        count
    };
    middle.max(2).min(count).min(PreloadBudget::MAX_RANKED)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn featured_and_middle_rows_precede_partial_edges() {
        let original: Vec<_> = (1..=9)
            .map(|i| VideoLink::parse(&format!("av{i}")).unwrap())
            .collect();
        let mut links = original.clone();
        assert_eq!(rank(&mut links, true, 2), 5);
        assert_eq!(links[0], original[0]);
        assert_eq!(links[1..5], original[3..7]);
        assert_eq!(rank(&mut links[..1], true, 2), 1);
        assert_eq!(rank(&mut [], false, 2), 0);
    }

    fn pending(id: u64) -> Entry {
        Entry {
            id,
            scope: Rc::new(ReadScope::default()),
            link: VideoLink::parse(&format!("av{id}")).unwrap(),
            info: futures_util::future::pending().boxed_local().shared(),
            streams: None,
            claimed: Rc::new(Cell::new(false)),
            started: Arc::new(AtomicBool::new(true)),
        }
    }

    #[component]
    fn PreloadHarness() -> impl IntoElement {
        crate::with_shell(|shell| {
            let browser = browser(shell);
            browser.observe_preload();
            let p = browser.preload;
            let status = signal(String::new());
            let previous = stored(None);
            on_host_event("test.cmd", move |value| match value.as_str() {
                Some("drag" | "release") => {
                    let old = pending(1);
                    let mut next = pending(2);
                    next.streams = Some(futures_util::future::pending().boxed_local().shared());
                    previous.replace(Some(old.scope.context(Priority::Background)));
                    let link = next.link.clone();
                    p.jobs.with(|jobs| jobs.extend([old, next]));
                    p.pressed.replace(Some((1, true)));
                    browser.release_priority();
                    if value == "drag" {
                        browser.prioritize(link);
                    }
                }
                Some("seed") => {
                    let entry = pending(3);
                    previous.replace(Some(entry.scope.context(Priority::Background)));
                    p.jobs.with(|jobs| jobs.push(entry));
                }
                Some("account") => shell.identity_epoch.update(|epoch| *epoch += 1),
                Some("autoplay") => shell
                    .preferences
                    .update(|prefs| prefs.autoplay = !prefs.autoplay),
                Some("check") => {
                    let cancelled =
                        previous.with(|old| old.as_ref().is_some_and(|ctx| ctx.cancelled()));
                    let count = p.jobs.with(|jobs| jobs.len());
                    status.set(format!("cancelled={cancelled} jobs={count}"));
                }
                _ => {}
            });
            let tap = pending(4);
            let target = tap.link.clone();
            let link = tap.link.clone();
            let seed = tap.clone();
            on_host_event("test.tap", move |_| {
                p.jobs.with(|jobs| jobs.push(seed.clone()))
            });
            let card = view().test_id("tap").size(px(44.)).on_press(move || {
                let (_, handoff) = browser.claim_upload(&target);
                status.set(format!("claimed={}", handoff.is_some()));
            });
            view()
                .child(text(move || status.get()))
                .child(browser.bind_preload(card, move || Some(link.clone())))
        })
    }

    fn harness() -> Result<(mobile_client::IsolatedProcessGuard, nsh_testing::Headless), String> {
        use nsh_core::platform::{Network, NetworkKind};
        let (root, mut ui) = super::super::space_dm_test::start_harness_observed::<PreloadHarness>(
            nsh_engine::Clock::manual(std::time::SystemTime::UNIX_EPOCH),
            390.,
            844.,
            390,
            |_, _| {},
        )?;
        ui.wait_for("id:tap")?;
        ui.pause_clock()?;
        ui.set_environment("wifi", |e| e.network = Network::new(NetworkKind::Wifi))?;
        ui.run_for(Duration::from_millis(40))?;
        Ok((root, ui))
    }

    #[test]
    fn tap_claims_prefetch_before_release_cleanup() -> Result<(), String> {
        let (_root, mut ui) = harness()?;
        ui.send_host_event("test.tap", json!(true))?;
        ui.press("id:tap")?;
        ui.wait_for("text:claimed=true")?;
        Ok(())
    }

    #[test]
    fn next_touch_cancels_the_previous_drag() -> Result<(), String> {
        for action in ["drag", "release"] {
            let (_root, mut ui) = harness()?;
            ui.send_host_event("test.cmd", json!(action))?;
            ui.run_for(Duration::from_millis(50))?;
            ui.send_host_event("test.cmd", json!("check"))?;
            ui.wait_for("text:cancelled=true jobs=1")
                .map_err(|e| format!("{action} {e}"))?;
        }
        Ok(())
    }

    #[test]
    fn invalidate_preloads_on_network_background_account_and_playback_changes() -> Result<(), String>
    {
        use nsh_core::platform::{Network, NetworkKind};
        let (_root, mut ui) = harness()?;
        for action in ["cellular", "wifi", "background", "account", "autoplay"] {
            ui.send_host_event("test.cmd", json!("seed"))?;
            ui.send_host_event("test.cmd", json!("check"))?;
            ui.wait_for("text:cancelled=false jobs=1")?;
            match action {
                "cellular" => ui.set_environment(action, |e| {
                    e.network = Network::new(NetworkKind::Cellular).expensive(true)
                })?,
                "wifi" => {
                    ui.set_environment(action, |e| e.network = Network::new(NetworkKind::Wifi))?
                }
                "background" => {
                    ui.set_environment(action, |e| e.lifecycle = Lifecycle::Background)?
                }
                _ => ui.send_host_event("test.cmd", json!(action))?,
            }
            ui.run_for(Duration::from_millis(40))?;
            ui.send_host_event("test.cmd", json!("check"))?;
            ui.wait_for("text:cancelled=true jobs=0")
                .map_err(|e| format!("{action} {e}"))?;
            if action == "background" {
                ui.set_environment("return", |e| e.lifecycle = Lifecycle::Active)?;
                ui.run_for(Duration::from_millis(40))?;
            }
        }
        Ok(())
    }

    #[test]
    fn queued_metadata_yields_to_playback_and_running_metadata_is_joined() {
        for started in [false, true] {
            let entry = pending(1);
            entry.started.store(started, Ordering::Relaxed);
            let context = entry.scope.context(Priority::Background);
            let mut work = Box::pin(Handoff { entry }.finish());
            assert_eq!(work.as_mut().now_or_never().is_none(), started);
            assert_eq!(context.cancelled(), !started);
            drop(work);
            assert!(context.cancelled());
        }
    }

    #[test]
    fn handoff_matches_default_part_and_ignores_start_time() {
        let a = VideoLink::parse("av1").unwrap();
        let mut b = a.clone();
        b.part = std::num::NonZeroU32::new(1);
        b.start = Some(Duration::from_secs(15));
        assert!(same_part(&a, &b));
        b.part = std::num::NonZeroU32::new(2);
        assert!(!same_part(&a, &b));
    }
}
