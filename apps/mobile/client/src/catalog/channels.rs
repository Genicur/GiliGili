//! Nested home destinations. The selection is part of the route so the grid,
//! its pagination and the return path always refer to the same query.
use super::*;
use app_core::{
    feed::WeeklyIssue,
    pgc::FollowStatus,
    pgc_browse::{FollowFilter, FollowSort, IndexCategory, IndexFilters},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FollowQuery {
    pub kind: BrowseKind,
    pub status: Option<FollowStatus>,
    pub updates_only: bool,
    pub sort: FollowSort,
}

impl FollowQuery {
    pub fn new(kind: BrowseKind, status: Option<FollowStatus>) -> Self {
        Self {
            kind,
            status,
            updates_only: false,
            sort: FollowSort::LastWatched,
        }
    }

    pub fn filter(self) -> FollowFilter {
        match self.status {
            None => FollowFilter::All,
            Some(FollowStatus::Plan) => FollowFilter::Plan,
            Some(FollowStatus::Watching) => FollowFilter::Watching,
            Some(FollowStatus::Finished) => FollowFilter::Finished,
            Some(FollowStatus::Unfollowed) => FollowFilter::All,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Channel {
    Following(FollowQuery),
    Rank(RankCategory),
    Weekly(WeeklyIssue),
    Index(IndexCategory, Arc<IndexFilters>),
}

impl Channel {
    pub fn tab(&self) -> Home {
        match self {
            Self::Following(query) => match query.kind {
                BrowseKind::Anime => Home::Anime,
                BrowseKind::Film => Home::Film,
            },
            Self::Rank(_) => Home::Ranking,
            Self::Weekly(_) => Home::Weekly,
            Self::Index(IndexCategory::Anime, _) => Home::Anime,
            Self::Index(IndexCategory::Film(_), _) => Home::Film,
        }
    }

    pub(super) fn page(
        &self,
        app: &Application,
        cursor: Option<&Cursor>,
        rules: &Filters,
        refresh: bool,
    ) -> Result<Loaded, RequestError> {
        if let Self::Index(category, filters) = self
            && filters.has_multiple()
        {
            let position = match cursor {
                Some(Cursor::Index(position)) => Some(position.as_ref()),
                None => None,
                _ => return Err(RequestError::Unavailable("索引分页位置无效。".into())),
            };
            let cookie = app.search_cookie(false)?;
            let (items, next) = filters.load_batch(position, |query, number| {
                app.season_directory()
                    .pgc_index_page(*category, query, number, cookie.as_ref())
            })?;
            let mut page = seasons(series::Page { items, next: None });
            page.next = next.map(|p| Cursor::Index(Box::new(p)));
            return Ok(page.into());
        }
        let number = page_number(cursor)?;
        if number != NonZeroU32::MIN && !matches!(self, Self::Index(..)) {
            return Err(RequestError::Unavailable("此列表没有下一页。".into()));
        }
        let page = match self {
            Self::Following(query) => {
                let listing = series::following(
                    app,
                    query.kind,
                    query.filter(),
                    query.updates_only,
                    query.sort,
                    refresh,
                )?;
                return Ok(Loaded {
                    follows: listing.follows,
                    follow_total: Some(listing.total),
                    ..Loaded::owned(
                        Page {
                            items: listing.cards,
                            next: None,
                        },
                        listing.identity,
                    )
                });
            }
            Self::Rank(category) => {
                let reader = Reader::selected(app, Purpose::Recommendations)?;
                feed::list(
                    app,
                    Listing::Ranking(*category),
                    &reader,
                    PageRequest::Initial,
                    rules,
                )
            }
            Self::Weekly(issue) => {
                let reader = Reader::selected(app, Purpose::Recommendations)?;
                let listing = Listing::Weekly {
                    number: issue.number,
                    uid: reader.uid(),
                };
                feed::list(app, listing, &reader, PageRequest::Initial, rules)
            }
            Self::Index(category, filters) => Ok(seasons(series::index_page(
                app, *category, filters, number,
            )?)),
        }?;
        Ok(page.into())
    }
}

impl Browse {
    pub fn tab(&self) -> Option<Home> {
        match self {
            Browse::Home(tab) => Some(*tab),
            Browse::Channel(channel) => Some(channel.tab()),
            _ => None,
        }
    }

    pub fn portrait(&self) -> bool {
        match self {
            Self::Search(query) => query.portrait(),
            Self::Library(
                library::Query::Category(app_core::favorites::FavoriteCategory::Pgc(..)),
                _,
            ) => true,
            Self::Channel(Channel::Rank(category)) => matches!(
                category,
                RankCategory::Anime
                    | RankCategory::Movie
                    | RankCategory::Documentary
                    | RankCategory::Tv
                    | RankCategory::Variety
            ),
            _ => matches!(self.tab(), Some(Home::Anime | Home::Film)),
        }
    }
}

pub fn issues(app: &Application) -> Result<Vec<WeeklyIssue>, RequestError> {
    let reader = Reader::selected(app, Purpose::Recommendations)?;
    issues_for(app, &reader)
}

pub(super) fn issues_for(
    app: &Application,
    reader: &Reader,
) -> Result<Vec<WeeklyIssue>, RequestError> {
    let mut issues = app.feeds().weekly_issues(reader.cookie().as_ref())?;
    issues.sort_by_key(|issue| std::cmp::Reverse(issue.number));
    issues.dedup_by_key(|issue| issue.number);
    issues.truncate(1024);
    Ok(issues)
}

pub struct Year {
    pub label: String,
    pub issues: Vec<WeeklyIssue>,
}

pub fn years(app: &Application) -> Result<Vec<Year>, RequestError> {
    let mut groups: Vec<Year> = Vec::new();
    for issue in issues(app)? {
        let label = ui_model::weekly::issue_year(&issue)
            .map(|year| format!("{year:04} 年"))
            .unwrap_or_else(|| "其他期数".into());
        if let Some(year) = groups.iter_mut().find(|year| year.label == label) {
            year.issues.push(issue);
        } else {
            groups.push(Year {
                label,
                issues: vec![issue],
            });
        }
    }
    Ok(groups)
}

pub(super) fn seasons(page: series::Page) -> Page {
    Page {
        items: page
            .items
            .into_iter()
            .filter(|card| !card.target.is_course())
            .map(|card| Card {
                target: Target::Series(card.target),
                title: card.title,
                owner: card.details.join(" · "),
                badge: card.badge,
                cover: card.cover,
                duration: None,
                views: None,
                document: None,
                post: None,
                published: None,
                owner_id: None,
                danmaku: None,
                viewed_at: None,
                history_key: None,
                progress: None,
            })
            .collect(),
        next: page.next.map(Cursor::Page),
    }
}
