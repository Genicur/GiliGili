use super::*;

const KEYS: &[u8] = b"asdfghjklqwertyuiopzxcvbnm";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::features::feed) struct Jump {
    start: usize,
    count: usize,
    revision: u64,
    group: Option<usize>,
    activate: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Prefix(Jump),
    Select { index: usize, activate: bool },
}

impl Jump {
    pub(super) fn prefix(self) -> String {
        self.group
            .map_or_else(String::new, |n| char::from(KEYS[n]).to_string())
    }

    fn label(self, index: usize) -> Option<String> {
        let i = index.checked_sub(self.start)?;
        if i >= self.count {
            return None;
        }
        let n = KEYS.len();
        let last = char::from(KEYS[i % n]);
        if self.count <= n {
            return Some(last.to_string());
        }
        match self.group {
            Some(group) => (i / n == group).then(|| last.to_string()),
            None => Some(format!("{}{last}", char::from(KEYS[i / n]))),
        }
    }

    fn key(self, key: char) -> Option<Hit> {
        let n = KEYS.len();
        let letter = KEYS
            .iter()
            .position(|&ch| char::from(ch) == key.to_ascii_lowercase())?;
        let activate = self.activate || key.is_ascii_uppercase();
        if self.count > n && self.group.is_none() {
            return (letter * n < self.count).then_some(Hit::Prefix(Self {
                group: Some(letter),
                activate,
                ..self
            }));
        }
        let i = self.group.unwrap_or_default() * n + letter;
        (i < self.count).then_some(Hit::Select {
            index: self.start + i,
            activate,
        })
    }
}

pub(super) fn listen(b: Browser) {
    effect(move || {
        b.route.with(|_| ());
        b.shell.identity_epoch.get();
        b.shell.ui_ctx.get();
        b.shell.terminal_focused.get();
        b.revision.get();
        b.terminal_grid();
        if b.jump.get_untracked().is_some() {
            b.jump.set(None);
        }
    });
}

impl Browser {
    fn visible_jump(self) -> Option<Jump> {
        let (start, last) = self.visible.get()?;
        let count = self
            .count
            .get_untracked()
            .min(last.saturating_add(1))
            .saturating_sub(start)
            .min(KEYS.len() * KEYS.len());
        (count > 0).then(|| Jump {
            start,
            count,
            revision: self.revision.get_untracked(),
            group: None,
            activate: false,
        })
    }

    pub(super) fn jump_key(self, key: &str) {
        if key == "cancel"
            || !untracked(|| self.terminal_grid())
            || !self.shell.terminal_focused.get_untracked()
        {
            self.jump.set(None);
            return;
        }
        if key == "start" {
            self.shell.note_key_input();
            self.confirm.cancel();
            let jump = self.visible_jump();
            if jump.is_none() {
                self.notify("当前没有可跳转的卡片");
            }
            self.jump.set(jump);
            return;
        }
        let Some(jump) = self.jump.get_untracked() else {
            return;
        };
        if key == "erase" && jump.group.is_some() {
            self.jump.set(Some(Jump {
                group: None,
                activate: false,
                ..jump
            }));
            return;
        }
        let Some(result) = key
            .chars()
            .next()
            .filter(|_| key.len() == 1)
            .and_then(|c| jump.key(c))
        else {
            return;
        };
        match result {
            Hit::Prefix(prefix) => self.jump.set(Some(prefix)),
            Hit::Select { index, activate } => {
                self.jump.set(None);
                if self.visible_jump().is_none_or(|now| {
                    now.start != jump.start
                        || now.revision != jump.revision
                        || now.count != jump.count
                }) {
                    return;
                }
                if !self.rows.with(|rows| {
                    rows.items.get(index).is_some_and(|c| {
                        !self
                            .dismissed
                            .with_untracked(|m| m.contains_key(&c.target.key()))
                    })
                }) {
                    self.notify("该卡片已移除");
                    return;
                }
                self.restore.cancel();
                self.anchor.replace(index);
                self.shell.note_key_input();
                self.focus.set(Focus::Card(index));
                self.route.with_untracked(|route| {
                    self.reveal_card(
                        index,
                        self.geometry.get_untracked(),
                        self.shell.policy_untracked(),
                        route,
                    )
                });
                if activate {
                    self.show(index);
                }
            }
        }
    }

    pub(in crate::features::feed) fn bind_jump(
        self,
        tile: View,
        index: impl Fn() -> usize + Copy + 'static,
    ) -> View {
        let cell = crate::terminal_cell();
        tile.child(dynamic(move || {
            let keys = self.jump.get()?.label(index())?;
            let overlay = element_ref();
            let offset = signal(None::<f32>);
            spawn(async move {
                next_frame().await;
                if let Some(bounds) = overlay.measure().await
                    && let Some(list) = self.list.measure().await
                {
                    let top = bounds.page.y.0;
                    let y = hint_offset(
                        top,
                        bounds.frame.size.height.0,
                        list.page.y.0,
                        list.frame.size.height.0,
                        cell.height.0,
                    );
                    offset.set(Some(y));
                }
            });
            Some(
                view()
                    .absolute()
                    .inset_0()
                    .element_ref(&overlay)
                    .pointer_events(PointerEvents::None)
                    .child(dynamic(move || {
                        let row = view().absolute().left_0().right_0().items_start();
                        let row = if let Some(top) = offset.get() {
                            row.top(px(top))
                        } else {
                            row.top_0()
                        };
                        Some(
                            row.child(
                                view()
                                    .role(AccessibilityRole::Image)
                                    .flex_row()
                                    .h(cell.height)
                                    .px(cell.width)
                                    .bg(tokens::ACCENT_FILL)
                                    .child(
                                        label(keys.to_ascii_uppercase(), 15., tokens::ON_ACCENT)
                                            .font_weight(FontWeight::BOLD),
                                    ),
                            ),
                        )
                    })),
            )
        }))
    }
}

fn hint_offset(top: f32, height: f32, list_top: f32, list_height: f32, row: f32) -> f32 {
    let start = top.max(list_top);
    let end = (top + height).min(list_top + list_height);
    let snapped = (start / row).ceil() * row;
    let y = if snapped + row <= end {
        snapped
    } else {
        ((end - row) / row).floor() * row
    };
    (y - top).clamp(0., (height - row).max(0.))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn labels_center_in_the_visible_portion_of_each_card() {
        for top in [-109., -61., 81., 271., 319.] {
            let y = top + hint_offset(top, 176., 16., 352., 16.);
            assert!((16.0..=352.0).contains(&y));
            assert!(y >= top && y + 16. <= top + 176.);
            assert_eq!(y % 16., 0.);
        }
    }

    fn hints(count: usize) -> Jump {
        Jump {
            start: 244,
            revision: 2,
            count,
            group: None,
            activate: false,
        }
    }

    #[test]
    fn shortcut_positions_are_relative_to_the_first_visible_item() {
        for count in [1, 9, 26, 27, 53, KEYS.len() * KEYS.len()] {
            let jump = hints(count);
            assert_eq!(jump.label(243), None);
            assert_eq!(jump.label(244 + count), None);
            for index in 244..244 + count {
                let label = jump.label(index).unwrap();
                let mut chars = label.chars();
                let first = chars.next().unwrap();
                let hit = match jump.key(first).unwrap() {
                    Hit::Prefix(group) => {
                        let next = chars.next().unwrap();
                        assert_eq!(group.label(index).as_deref(), Some(&label[1..]));
                        group.key(next).unwrap()
                    }
                    hit => hit,
                };
                assert!(
                    hit == Hit::Select {
                        index,
                        activate: false
                    }
                );
            }
        }
    }

    #[test]
    fn shift_activates_but_does_not_open_an_out_of_range_hint() {
        let jump = hints(3);
        assert!(
            jump.key('S')
                == Some(Hit::Select {
                    index: 245,
                    activate: true
                })
        );
        assert!(jump.key('F').is_none());
        let Some(Hit::Prefix(group)) = hints(27).key('S') else {
            panic!()
        };
        assert!(
            group.key('a')
                == Some(Hit::Select {
                    index: 270,
                    activate: true
                })
        );
        assert!(group.key('s').is_none());
    }
}
