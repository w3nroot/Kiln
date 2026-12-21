//! L'icône de la barre des menus : démarrer et arrêter les services sans revenir à la fenêtre.
//!
//! macOS seulement : ailleurs, ces fonctions ne font rien.

#[cfg(any(not(target_os = "macos"), test))]
use rsdev_core::services::{Command, Service};
// Les tests ne posent pas d'icône dans la barre des menus.
#[cfg(all(target_os = "macos", test))]
use tray_icon as _;

#[cfg(all(target_os = "macos", not(test)))]
mod mac {
    use rsdev_core::services::{Command, Service, Uuid};
    use tray_icon::{
        Icon, TrayIcon, TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    const SIZE: usize = 36;

    #[derive(Default)]
    pub struct Tray {
        icon: Option<TrayIcon>,
        /// Ce que le menu affiche : il n'est refait que si cela change.
        shown: Vec<(Uuid, String, bool)>,
    }

    /// Le masque de la marque Kiln (carré arrondi plein, K évidé), 36 × 36 : macOS teinte le modèle.
    /// Il vient de `assets/kiln-barre-menus.svg`.
    const MASK: &[u8; SIZE * SIZE] = include_bytes!("../../../assets/kiln-barre-menus-36.alpha");

    fn image() -> Option<Icon> {
        let mut rgba = vec![0u8; SIZE * SIZE * 4];
        for (pixel, alpha) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(MASK) {
            pixel[3] = *alpha;
        }
        Icon::from_rgba(rgba, SIZE as u32, SIZE as u32).ok()
    }

    fn menu(services: &[Service]) -> tray_icon::menu::Result<Menu> {
        let menu = Menu::new();
        for service in services {
            let (verb, mark) = match service.active {
                true => ("stop", "●"),
                false => ("start", "○"),
            };
            let item = MenuItem::with_id(
                format!("{verb}:{}", service.id),
                format!("{mark}  {}", service.draft.name),
                true,
                None,
            );
            menu.append(&item)?;
        }
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&MenuItem::with_id("start-all", "Tout démarrer", true, None))?;
        menu.append(&MenuItem::with_id("stop-all", "Tout arrêter", true, None))?;
        Ok(menu)
    }

    impl Tray {
        /// Doit être appelé sur le thread principal.
        pub fn update(&mut self, services: &[Service]) {
            if services.is_empty() {
                self.icon = None;
                self.shown.clear();
                return;
            }
            let shown: Vec<_> = services
                .iter()
                .map(|s| (s.id, s.draft.name.clone(), s.active))
                .collect();
            if self.icon.is_some() && shown == self.shown {
                return;
            }
            let Ok(menu) = menu(services) else {
                return;
            };
            match &self.icon {
                Some(icon) => icon.set_menu(Some(Box::new(menu))),
                None => {
                    let Some(image) = image() else {
                        return;
                    };
                    self.icon = TrayIconBuilder::new()
                        .with_menu(Box::new(menu))
                        .with_icon_templated(image)
                        .with_tooltip("Kiln : services")
                        .build()
                        .ok();
                }
            }
            self.shown = shown;
        }

        /// Les choix faits dans le menu depuis le dernier appel.
        pub fn commands(&self) -> Vec<Command> {
            MenuEvent::receiver()
                .try_iter()
                .filter_map(|event| match event.id.0.split_once(':') {
                    Some(("start", id)) => id.parse().ok().map(Command::Start),
                    Some(("stop", id)) => id.parse().ok().map(Command::Stop),
                    _ if event.id.0 == "start-all" => Some(Command::StartAll),
                    _ if event.id.0 == "stop-all" => Some(Command::StopAll),
                    _ => None,
                })
                .collect()
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
pub use mac::Tray;

#[cfg(any(not(target_os = "macos"), test))]
#[derive(Default)]
pub struct Tray {}

#[cfg(any(not(target_os = "macos"), test))]
impl Tray {
    pub fn update(&mut self, _: &[Service]) {}

    pub fn commands(&self) -> Vec<Command> {
        Vec::new()
    }
}
