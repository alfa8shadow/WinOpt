use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, TrayIconId,
    menu::{Menu, MenuEvent, MenuItem},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ExitApplication,
}

pub struct TrayIntegration {
    // Keeping the native handle alive keeps the icon visible in the system tray.
    _icon: TrayIcon,
    actions: std::sync::mpsc::Receiver<TrayAction>,
}

impl TrayIntegration {
    pub fn new(context: &eframe::egui::Context) -> Result<Self, String> {
        let menu = Menu::new();
        let show_item =
            MenuItem::with_id("winopt-show", "Открыть WinOpt / Open WinOpt", true, None);
        let exit_item = MenuItem::with_id("winopt-exit", "Выход / Exit WinOpt", true, None);
        let show_item_id = show_item.id().clone();
        let exit_item_id = exit_item.id().clone();

        menu.append(&show_item)
            .map_err(|error| format!("could not add the Open menu item: {error}"))?;
        menu.append(&exit_item)
            .map_err(|error| format!("could not add the Exit menu item: {error}"))?;

        let icon = create_icon()?;
        let icon_id = TrayIconId::new("winopt-main");
        let (send, actions) = std::sync::mpsc::channel();
        // Install handlers before Windows can send the first tray event.
        let clicks = send.clone();
        let wake = context.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if is_open_click(&event, &icon_id) && clicks.send(TrayAction::ShowWindow).is_ok() {
                wake.request_repaint();
            }
        }));
        let wake = context.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = if event.id == show_item_id {
                TrayAction::ShowWindow
            } else if event.id == exit_item_id {
                TrayAction::ExitApplication
            } else {
                return;
            };
            if send.send(action).is_ok() {
                wake.request_repaint();
            }
        }));
        let tray_icon = TrayIconBuilder::new()
            .with_id("winopt-main")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("WinOpt — работает в фоне / running in the background")
            .with_icon(icon)
            .build()
            .map_err(|error| format!("could not create the WinOpt tray icon: {error}"))?;
        Ok(Self {
            _icon: tray_icon,
            actions,
        })
    }

    pub fn poll_action(&self) -> Option<TrayAction> {
        let mut action = None;
        for event in self.actions.try_iter() {
            if event == TrayAction::ExitApplication {
                return Some(event);
            }
            action = Some(event);
        }
        action
    }
}

fn is_open_click(event: &TrayIconEvent, icon_id: &TrayIconId) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            id,
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } | TrayIconEvent::DoubleClick {
            id,
            button: MouseButton::Left,
            ..
        } if id == icon_id
    )
}

fn create_icon() -> Result<Icon, String> {
    const SIZE: usize = 32;
    let pixels = create_icon_pixels(SIZE);
    Icon::from_rgba(pixels, SIZE as u32, SIZE as u32)
        .map_err(|error| format!("could not create the WinOpt tray bitmap: {error}"))
}

pub(super) fn create_icon_pixels(size: usize) -> Vec<u8> {
    let mut pixels = vec![0_u8; size * size * 4];
    let radius = 6_i32;

    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let dx = if x < radius {
                radius - x
            } else if x >= size as i32 - radius {
                x - (size as i32 - radius - 1)
            } else {
                0
            };
            let dy = if y < radius {
                radius - y
            } else if y >= size as i32 - radius {
                y - (size as i32 - radius - 1)
            } else {
                0
            };
            if dx == 0 || dy == 0 || dx * dx + dy * dy <= radius * radius {
                set_pixel(&mut pixels, size, x, y, [30, 34, 43, 255]);
            }
        }
    }

    // Draw a simple high-contrast W glyph so the tray icon remains legible
    // at the small sizes used by the Windows notification area.
    draw_line(&mut pixels, size, (6, 9), (10, 24));
    draw_line(&mut pixels, size, (10, 24), (16, 13));
    draw_line(&mut pixels, size, (16, 13), (22, 24));
    draw_line(&mut pixels, size, (22, 24), (26, 9));
    pixels
}

fn draw_line(pixels: &mut [u8], size: usize, start: (i32, i32), end: (i32, i32)) {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let steps = dx.abs().max(dy.abs()).max(1) * 2;
    for step in 0..=steps {
        let progress = step as f32 / steps as f32;
        let x = (start.0 as f32 + dx as f32 * progress).round() as i32;
        let y = (start.1 as f32 + dy as f32 * progress).round() as i32;
        for offset_x in -1..=1 {
            for offset_y in -1..=1 {
                set_pixel(
                    pixels,
                    size,
                    x + offset_x,
                    y + offset_y,
                    [255, 137, 105, 255],
                );
            }
        }
    }
}

fn set_pixel(pixels: &mut [u8], size: usize, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
        return;
    }
    let index = (y as usize * size + x as usize) * 4;
    pixels[index..index + 4].copy_from_slice(&color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_click_opens_the_window_only_for_this_tray_icon() {
        let own_icon = TrayIconId::new("winopt-test");
        let other_icon = TrayIconId::new("other-test");
        let left_click = TrayIconEvent::Click {
            id: own_icon.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
        };
        let right_click = TrayIconEvent::Click {
            id: own_icon.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: MouseButton::Right,
            button_state: MouseButtonState::Up,
        };
        let other_click = TrayIconEvent::Click {
            id: other_icon,
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
        };

        assert!(is_open_click(&left_click, &own_icon));
        assert!(!is_open_click(&right_click, &own_icon));
        assert!(!is_open_click(&other_click, &own_icon));
    }

    #[test]
    fn mouse_down_does_not_open_the_window_twice() {
        let own_icon = TrayIconId::new("winopt-test-down");
        let mouse_down = TrayIconEvent::Click {
            id: own_icon.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: MouseButton::Left,
            button_state: MouseButtonState::Down,
        };

        assert!(!is_open_click(&mouse_down, &own_icon));
    }

    #[test]
    fn double_left_click_opens_the_window() {
        let own_icon = TrayIconId::new("winopt-test-double");
        let double_click = TrayIconEvent::DoubleClick {
            id: own_icon.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect: tray_icon::Rect::default(),
            button: MouseButton::Left,
        };

        assert!(is_open_click(&double_click, &own_icon));
    }

    #[test]
    fn tray_icon_bitmap_has_valid_rgba_dimensions_and_visible_pixels() {
        let pixels = create_icon_pixels(32);
        assert_eq!(pixels.len(), 32 * 32 * 4);
        let (rgba_pixels, remainder) = pixels.as_chunks::<4>();
        assert!(remainder.is_empty());
        assert!(rgba_pixels.iter().any(|pixel| pixel[3] != 0));
        assert!(
            rgba_pixels
                .iter()
                .all(|pixel| pixel[3] == 0 || pixel[3] == 255)
        );
    }
}
