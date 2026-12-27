use super::*;
use mobile_client::rich::{Picture, thumbnail};
use ui_nsh_widgets::gallery::{self, Lightbox};

#[derive(Clone, Copy)]
pub(crate) struct Gallery {
    lightbox: Lightbox,
    tv: bool,
}

impl Gallery {
    pub fn new(shell: Shell) -> Self {
        Self {
            lightbox: Lightbox::new(shell.tv, shell.keys, crate::kit::transition::overlay),
            tv: shell.tv,
        }
    }
    pub fn show(self, pictures: Vec<Picture>, index: usize) {
        if self.tv {
            return;
        }
        self.lightbox.show(
            pictures
                .into_iter()
                .map(|p| gallery::Picture {
                    thumbnail: thumbnail(&p.url, 96),
                    url: p.url,
                    size: p.size,
                })
                .collect(),
            index,
        );
    }
    pub fn visible(self) -> bool {
        self.lightbox.visible()
    }
    pub fn key(self, key: &str) -> bool {
        self.lightbox.key(key)
    }
    pub fn view(self) -> impl IntoElement {
        self.lightbox.view()
    }
}
