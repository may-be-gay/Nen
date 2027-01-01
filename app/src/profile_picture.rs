use super::*;
use crate::library::ProfilePicture;
use egui::{Response, Sense, TextureId, vec2};
use std::sync::OnceLock;

fn allowed(provider: &str, url: &str) -> bool {
    let path = url.split('?').next().unwrap_or_default();
    let file = path.rsplit('/').next().unwrap_or_default();
    if url.len() > 2048
        || file.is_empty()
        || file.to_ascii_lowercase().starts_with("default")
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    match provider {
        ANI => [
            "https://s4.anilist.co/file/anilistcdn/user/avatar/",
            "https://s5.anilist.co/file/anilistcdn/user/avatar/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix)),
        MAL => [
            "https://cdn.myanimelist.net/images/userimages/",
            "https://cdn.myanimelist.net/s/common/userimages/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix)),
        _ => false,
    }
}

pub(super) fn anilist(avatar: &Value) -> Option<String> {
    ["medium", "large"]
        .into_iter()
        .filter_map(|size| avatar[size].as_str())
        .find(|url| allowed(ANI, url))
        .map(str::to_owned)
}
pub(super) fn myanimelist(photo: &Value) -> Option<String> {
    photo
        .as_str()
        .filter(|url| allowed(MAL, url))
        .map(str::to_owned)
}

pub(in crate::app) fn comment_avatar(url: &str) -> bool {
    (allowed(ANI, url) || allowed(MAL, url))
        && url
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":/._~-?&=".contains(&b))
        && !url.split(['/', '?']).any(|part| matches!(part, "." | ".."))
}

pub(in crate::app) fn load_comment_avatar(ctx: &Context, url: &str) -> Option<TextureHandle> {
    if !comment_avatar(url) {
        return None;
    }
    Portrait::load(ctx, url)
}

// Keep textures with the sign-in. An outstanding request cannot populate a
// different account after a disconnect, change of picture or profile switch.
pub(super) struct Portrait {
    url: Option<String>,
    image: Arc<OnceLock<Option<TextureHandle>>>,
    started: Option<Instant>,
}

impl Portrait {
    pub(super) fn new(url: Option<String>) -> Self {
        Self {
            url,
            image: Arc::default(),
            started: None,
        }
    }

    pub(super) fn update(&mut self, url: Option<String>) {
        if self.url != url {
            *self = Self::new(url);
        }
    }

    fn load(ctx: &Context, url: &str) -> Option<TextureHandle> {
        let bytes = catalog::fetch(
            url,
            None,
            &["--max-time", "6", "--proto", "=https", "--max-redirs", "0"],
        )
        .ok()?;
        let img = App::decode_image(&bytes)?;
        let side = img.width().min(img.height());
        let square = img
            .crop_imm(
                (img.width() - side) / 2,
                (img.height() - side) / 2,
                side,
                side,
            )
            .thumbnail(120, 120)
            .to_rgba8();
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [square.width() as usize, square.height() as usize],
            square.as_raw(),
        );
        Some(ctx.load_texture("profile picture", image, Default::default()))
    }

    fn texture(&mut self, ctx: &Context, provider: &str) -> Option<TextureId> {
        let url = self.url.as_deref()?;
        if let Some(Some(image)) = self.image.get() {
            return Some(image.id());
        }
        if self
            .started
            .is_none_or(|start| start.elapsed() >= Duration::from_secs(120))
            && allowed(provider, url)
        {
            self.started = Some(Instant::now());
            self.image = Arc::default();
            let dest = self.image.clone();
            let url = url.to_owned();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let _ = dest.set(Self::load(&ctx, &url));
                ctx.request_repaint();
            });
        }
        None
    }
}

impl Accounts {
    fn texture(&mut self, ctx: &Context, choice: ProfilePicture) -> Option<TextureId> {
        let providers: &[&str] = match choice {
            ProfilePicture::Automatic => &[ANI, MAL],
            ProfilePicture::AniList => &[ANI],
            ProfilePicture::MyAnimeList => &[MAL],
            ProfilePicture::UserIcon => &[],
        };
        for &provider in providers {
            if let Some(account) = self.users.get_mut(provider) {
                let picture = &mut account.picture;
                let texture = picture.texture(ctx, provider);
                if texture.is_some() || (picture.started.is_some() && picture.image.get().is_none())
                {
                    return texture;
                }
            }
        }
        None
    }

    pub(in crate::app) fn portrait(
        &mut self,
        ui: &mut Ui,
        choice: ProfilePicture,
        size: f32,
        editable: bool,
    ) -> Response {
        let sense = if editable {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(size, size), sense);
        let radius = size / 2.;
        let editing = editable && (response.hovered() || response.has_focus());
        if let Some(id) = self.texture(ui.ctx(), choice) {
            // Tint the rounded image itself so the antialiased edge darkens too.
            egui::Image::new((id, rect.size()))
                .corner_radius(radius.ceil() as u8)
                .tint(if editing {
                    Color32::from_gray(100)
                } else {
                    Color32::WHITE
                })
                .paint_at(ui, rect);
        } else {
            let bg = ui.visuals().text_edit_bg_color();
            ui.painter().circle_filled(
                rect.center(),
                radius,
                if editing {
                    bg.lerp_to_gamma(Color32::BLACK, 0.61)
                } else {
                    bg
                },
            );
            if !editing {
                chrome::icon(ui, "Account", rect.center(), ui.visuals().weak_text_color());
            }
        }
        if editing {
            chrome::icon(ui, "Edit", rect.center(), Color32::WHITE);
        }
        response
    }
}

impl App {
    pub(in crate::app) fn comment_portrait(&mut self, ui: &mut Ui, size: f32) -> Response {
        let choice = if self.lib.private || self.gate.is_guest() || self.gate.locked() {
            ProfilePicture::UserIcon
        } else {
            self.profiles.picture(self.profiles.active)
        };
        self.accounts.portrait(ui, choice, size, false)
    }

    pub(super) fn profile_picture(&mut self, ui: &mut Ui, id: u32, size: f32) -> Option<Response> {
        let active = self.profiles.active == id && !self.lib.private;
        let choice = if active {
            self.profiles.picture(id)
        } else {
            ProfilePicture::UserIcon
        };
        let editable =
            active && (self.accounts.has_connections() || choice != ProfilePicture::Automatic);
        let picture = self.accounts.portrait(ui, choice, size, editable);
        if !editable {
            return None;
        }
        let picture = picture
            .on_hover_text("Change profile picture")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        picture.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Change profile picture")
        });
        Some(picture)
    }

    pub(super) fn picture_menu(&mut self, ui: &Ui, picture: Response) {
        if !picture.clicked() && !picture.context_menu_opened() {
            return;
        }
        let id = self.profiles.active;
        let choice = self.profiles.picture(id);
        let mut menu = Menu::new();
        menu.option(
            Some(ProfilePicture::Automatic),
            "Refresh",
            ProfilePicture::Automatic.label(),
            None,
            choice == ProfilePicture::Automatic,
        );
        for source in [ProfilePicture::AniList, ProfilePicture::MyAnimeList] {
            let image = self.accounts.texture(ui.ctx(), source);
            menu.option(
                image.map(|_| source),
                "Account",
                source.label(),
                image,
                choice == source,
            );
        }
        menu.option(
            Some(ProfilePicture::UserIcon),
            "Account",
            ProfilePicture::UserIcon.label(),
            None,
            choice == ProfilePicture::UserIcon,
        );
        if let Some(selected) =
            menu.show(egui::Popup::menu(&picture).gap(4.), Some("Profile picture"))
            && selected != choice
        {
            let mut profiles = self.profiles.clone();
            profiles.avatars.insert(id, selected);
            match profiles.save(&self.root) {
                Ok(()) => {
                    self.profiles = profiles;
                    self.profile_sync.changed();
                }
                Err(e) => self.notice = e.to_string(),
            }
        }
    }
}
