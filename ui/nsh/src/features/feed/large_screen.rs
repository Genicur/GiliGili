use super::*;
use crate::kit::navigation as chrome;

#[derive(Clone, PartialEq, Eq)]
enum ToolbarKind {
    Title,
    Channels,
    Home,
    Mine,
    Library,
    SocialTabs,
    SocialTopic,
    SocialTopics(String),
    SearchTerminal,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextualTool {
    History,
    RankQueue,
    Social { feed: bool },
    SocialNone,
    LiveOpen,
    SectionFind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LargeContentKind {
    SpaceAccount(std::num::NonZeroU64, nsh_client::creator::Section),
    Grid {
        directory: bool,
        posts: bool,
        header: GridHeader,
    },
}

impl Browser {
    pub(super) fn large_workspace(self) -> View {
        let ctx = self.shell.ui_ctx;
        let route = self.route;
        let header = computed(move || {
            if ctx.get().is_tv() && route.get() == Browse::Home(Home::Recommended) {
                return GridHeader::ContinueWatching;
            }
            if route.get() == Browse::Home(Home::Anime) {
                return GridHeader::Anime;
            }
            if route.get() == Browse::Home(Home::Film) {
                return GridHeader::Film;
            }
            if matches!(route.get(), Browse::Live(nsh_client::live::Browse::Hot, _)) {
                return GridHeader::Live;
            }
            self.revision.get();
            if self.count.get() > 0 && self.rows.with(|rows| rows.related.is_some()) {
                GridHeader::Related
            } else {
                GridHeader::None
            }
        });
        let content_kind = computed(move || {
            if let Some((uid, section)) = route.with(mine::space::account) {
                LargeContentKind::SpaceAccount(uid, section)
            } else {
                LargeContentKind::Grid {
                    directory: route.with(social::directory)
                        || (ctx.get().is_tablet() && route.with(filters::users)),
                    posts: route.with(social::posts),
                    header: header.get(),
                }
            }
        });
        let favorites = move || route.with(|r| library::favorites::active(ctx.get(), r));
        let wide = move || library::favorites::width(ctx.get()) > 0.;
        let content =
            view()
                .map(crate::kit::transition::changes_when(
                    ctx,
                    move || route.get(),
                    |old, new| {
                        if let Some(delta) = subpage_slide(old, new) {
                            return Some(delta);
                        }
                        match (old, new) {
                            (Browse::Creator(a), Browse::Creator(b))
                                if a.mine == b.mine && a.at.uid == b.at.uid =>
                            {
                                None
                            }
                            (_, Browse::Creator(_)) => Some(12.),
                            (Browse::Creator(_), _) => Some(-10.),
                            _ => None,
                        }
                    },
                ))
                .flex_1()
                .min_w_0()
                .child(when(
                    move || matches!(route.get(), Browse::Search(_)),
                    move || filters::search_toolbar(self, self.search_tabs),
                ))
                .child(when(favorites, move || self.favorites.bar(self)))
                .child(when(
                    move || !favorites() && route.with(|r| library::keyword(r).is_some()),
                    move || library::large_bar(self),
                ))
                .child(self.sections.bar(self))
                .child(when(
                    move || matches!(route.get(), Browse::Creator(_)),
                    move || {
                        when(
                            move || self.route.with(mine::space::own),
                            move || self.space.header(self),
                        )
                        .otherwise(move || self.creator.view(self))
                    },
                ))
                .child(when(
                    move || matches!(route.get(), Browse::Social(_)),
                    move || self.large_social_header(),
                ))
                .child(self.refresh_failure())
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .pr(move || px(ctx.get().overscan_padding().right))
                        .child(
                            when(move || route.get() == Browse::Mine, move || self.mine())
                                .otherwise(move || {
                                    swipe_from(self.shell, move |swipe, x| self.swipe(swipe, x))
                                        .flex_1()
                                        .min_w_0()
                                        .min_h_0()
                                        .child(
                                            when(
                                                move || matches!(route.get(), Browse::Social(_)),
                                                move || self.large_social_body(),
                                            )
                                            .otherwise(move || {
                                                dynamic(move || match content_kind.get() {
                                                    LargeContentKind::SpaceAccount(
                                                        uid,
                                                        section,
                                                    ) => untracked(|| {
                                                        self.space.account(self, uid, section)
                                                    }),
                                                    LargeContentKind::Grid {
                                                        directory,
                                                        posts,
                                                        header,
                                                    } => self
                                                        .grid_with_header(directory, posts, header),
                                                })
                                            }),
                                        )
                                }),
                        )
                        .child(self.grid_width.overlay(self)),
                )
                .pb(move || px(ctx.get().overscan_padding().bottom))
                .child(self.detail.audio_strip(self.shell));
        let content = view()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(when(
                move || favorites() && wide(),
                move || self.favorites.view(self),
            ))
            .child(content)
            .child(when(
                move || favorites() && !wide() && self.favorites.expanded.get(),
                move || self.favorites.view(self),
            ));
        let toolbar = self.workspace_toolbar();
        chrome::workspace(toolbar, self.browse_rail(), content).test_id("large-workspace")
    }

    fn history_arrow(self, forward: bool) -> View {
        let (tool, id) = if forward {
            (FORWARD_TOOL, "workspace-forward")
        } else {
            (BACK_TOOL, "workspace-back")
        };
        chrome::history_button(
            self.shell.ui_ctx,
            forward,
            move || self.can_travel(forward),
            move || self.focused(Focus::Tool(tool)),
            move || {
                self.shell.note_touch_input();
                self.select_tool(tool);
            },
        )
        .test_id(id)
    }

    fn workspace_toolbar(self) -> View {
        let ctx = self.shell.ui_ctx;
        let route = self.route;
        let contextual = move || route.with(|r| self.local_tool(r).is_some());
        let toolbar_kind = computed(move || {
            let page = route.get();
            let library = self.mine_primary(&page).is_some() && !self.history.editing.get();
            match page {
                Browse::Live(nsh_client::live::Browse::Following, _)
                | Browse::Channel(Channel::Following(_)) => ToolbarKind::Title,
                Browse::Live(..) => ToolbarKind::Channels,
                _ if page.tab().and_then(Primary::channel).is_some() => ToolbarKind::Channels,
                Browse::Home(_) | Browse::Channel(_) => ToolbarKind::Home,
                Browse::Mine => ToolbarKind::Mine,
                Browse::Social(ref query) => {
                    if self.shell.tv {
                        ToolbarKind::SocialTabs
                    } else if let nsh_client::social::Stream::Topics(ref term) = query.stream {
                        ToolbarKind::SocialTopics(term.clone())
                    } else if social::topic(&page) {
                        ToolbarKind::SocialTopic
                    } else {
                        ToolbarKind::SocialTabs
                    }
                }
                Browse::Search(_) if crate::terminal() => ToolbarKind::SearchTerminal,
                Browse::Search(_) => ToolbarKind::Search,
                _ if library => ToolbarKind::Library,
                _ => ToolbarKind::Title,
            }
        });
        let tabs = dynamic(move || {
            let kind = toolbar_kind.get();
            untracked(|| match kind {
                ToolbarKind::Title => self.page_title().into_element(),
                ToolbarKind::Channels => channels::large_toolbar(self).into_element(),
                ToolbarKind::Home => self.tab_strip(self.home_tabs).into_element(),
                ToolbarKind::Mine => self.large_mine_toolbar().into_element(),
                ToolbarKind::Library => self
                    .large_mine_toolbar()
                    .test_id("history-heading")
                    .into_element(),
                ToolbarKind::SocialTabs
                | ToolbarKind::SocialTopic
                | ToolbarKind::SocialTopics(_) => self.large_social_toolbar().into_element(),
                ToolbarKind::SearchTerminal => filters::terminal::query_field(self).into_element(),
                ToolbarKind::Search => {
                    let term = computed(move || {
                        route.with(|r| match r {
                            Browse::Search(query) => SharedString::from(query.term.clone()),
                            _ => SharedString::default(),
                        })
                    });
                    crate::kit::search::query_field(
                        ctx,
                        move || term.get(),
                        "search-open",
                        move || self.focused(Focus::Tool(SEARCH_TOOL)),
                        move || {
                            self.shell.note_touch_input();
                            self.search.set(true)
                        },
                    )
                    .into_element()
                }
            })
        });
        let contextual_tool = computed(move || match route.get() {
            Browse::History(_) => ContextualTool::History,
            route if channels::rank_queue(&route) => ContextualTool::RankQueue,
            Browse::Social(ref query) if !self.shell.tv => ContextualTool::Social {
                feed: matches!(
                    query.stream,
                    nsh_client::social::Stream::Timeline(_)
                        | nsh_client::social::Stream::Following(_)
                ),
            },
            Browse::Social(_) => ContextualTool::SocialNone,
            Browse::Live(..) if ctx.get().is_tablet() => ContextualTool::LiveOpen,
            _ => ContextualTool::SectionFind,
        });
        let recording_state = computed(move || {
            let mode = self.shell.preferences.with(|prefs| prefs.history_mode);
            let pill = mode != nsh_client::preferences::HistoryMode::Remember
                && ctx.get().content_width() >= 840.;
            (mode, pill)
        });
        let actions = chrome::actions()
            .child(when(
                move || contextual() && !route.with(social::topics),
                move || {
                    dynamic(move || match contextual_tool.get() {
                        ContextualTool::History => self.history_tools(),
                        ContextualTool::RankQueue => {
                            self.tool_icon(SEARCH_TOOL, PLAY, "播放全部", "play-list")
                        }
                        ContextualTool::Social { feed } => chrome::actions()
                            .child(self.tool_icon(SEARCH_TOOL, SOCIAL, "话题广场", "social-topics"))
                            .child((feed && self.shell.caps.secure_storage).then(move || {
                                chrome::toolbar_button(
                                    ctx,
                                    COMPOSE,
                                    "发布动态",
                                    || false,
                                    || false,
                                    move || {
                                        self.shell.note_touch_input();
                                        self.social.open_compose(self, None);
                                    },
                                )
                                .test_id("social-compose")
                            })),
                        ContextualTool::SocialNone => view(),
                        ContextualTool::LiveOpen => {
                            self.tool_icon(SEARCH_TOOL, LOG_IN, "打开直播间", "live-open")
                        }
                        ContextualTool::SectionFind => {
                            self.tool_icon(SEARCH_TOOL, FILTER, "在当前栏目搜索", "section-find")
                        }
                    })
                },
            ))
            .child(when(
                move || !matches!(route.get(), Browse::Search(_)),
                move || {
                    crate::kit::search::search_trigger(
                        ctx,
                        move || {
                            self.focused(Focus::Tool(if contextual() {
                                GLOBAL_TOOL
                            } else {
                                SEARCH_TOOL
                            }))
                        },
                        move || {
                            self.shell.note_touch_input();
                            self.search.set(true)
                        },
                    )
                },
            ))
            .child(when(
                move || !self.history.editing.get(),
                move || self.tool_icon(REFRESH_TOOL, REFRESH, "刷新", "refresh"),
            ))
            .child(when(
                move || route.with(|r| self.shows_recording(ctx.get(), r)),
                move || {
                    dynamic(move || {
                        let (mode, pill) = recording_state.get();
                        let focused = move || self.focused(Focus::Tool(RECORD_TOOL));
                        let press = move || {
                            self.shell.note_touch_input();
                            self.select_tool(RECORD_TOOL);
                        };
                        if mode == nsh_client::preferences::HistoryMode::Remember {
                            chrome::toolbar_button(
                                ctx,
                                EYE,
                                "本机观看和搜索记录",
                                focused,
                                || false,
                                press,
                            )
                        } else if pill {
                            crate::kit::pill_button(
                                ctx,
                                Some(HIDDEN),
                                mode.label(),
                                focused,
                                || true,
                                press,
                            )
                        } else {
                            chrome::toolbar_button(
                                ctx,
                                HIDDEN,
                                mode.label(),
                                focused,
                                || true,
                                press,
                            )
                        }
                        .test_id("recording-mode")
                    })
                },
            ));
        let travel = chrome::actions()
            .child(self.history_arrow(false))
            .child(self.history_arrow(true));
        chrome::toolbar_at(
            ctx,
            move || !matches!(route.get(), Browse::Search(_)),
            travel,
            tabs,
            actions,
        )
        .test_id("workspace-toolbar")
    }

    pub(super) fn shows_recording(self, ctx: UiContext, r: &Browse) -> bool {
        self.local_tool(r).is_none() || ctx.content_width() >= 640.
    }

    pub(super) fn local_tool(self, r: &Browse) -> Option<usize> {
        if matches!(r, Browse::History(_))
            || (!self.shell.tv && matches!(r, Browse::Social(_)))
            || (matches!(r, Browse::Live(..)) && self.shell.policy_untracked().is_tablet())
            || channels::rank_queue(r)
            || creator::searchable(r)
            || (library::keyword(r).is_some()
                && !library::favorites::active(self.shell.policy_untracked(), r))
        {
            Some(SEARCH_TOOL)
        } else {
            None
        }
    }
}
