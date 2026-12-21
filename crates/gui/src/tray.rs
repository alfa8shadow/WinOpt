use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent, TrayIconId,
    menu::{Menu, MenuEvent, MenuId, MenuItem},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ExitApplication,
}

pub struct TrayIntegration {
    // Keeping the native handle alive keeps the icon visible in the system tray.
    _icon: TrayIcon,
    icon_id: TrayIconId,
    show_item_id: MenuId,
    exit_item_id: MenuId,
}

impl TrayIntegration {
    pub fn new() -> Result<Self, String> {
        let menu = Menu::new();
        let show_item = MenuItem::with_id(
            "winopt-show",
            "Открыть WinOpt / Open WinOpt",
            true,
            None,
        );
        let exit_item = MenuItem::with_id(
            "winopt-exit",
            "Выход / Exit WinOpt",
            true,
            None,
        );
        let show_item_id = show_item.id().clone();
        let exit_item_id = exit_item.id().clone();

        menu.append(&show_item)
            .map_err(|error| format!("could not add the Open menu item: {error}"))?;
        menu.append(&exit_item)
            .map_err(|error| format!("could not add the Exit menu item: {error}"))?;

        let icon = create_icon()?;
        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("WinOpt — работает в фоне / running in the background")
            .with_icon(icon)
            .build()
            .map_err(|error| format!("could not create the WinOpt tray icon: {error}"))?;
        let icon_id = tray_icon.id().clone();

        Ok(Self {
            _icon: tray_icon,
            icon_id,
            show_item_id,
            exit_item_id,
        })
    }

    /// Menu events are polled from the GUI update loop, so no additional
    /// worker thread or permanent event handler is required.
    pub fn poll_action(&self) -> Option<TrayAction> {
        let mut action = None;
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    id,
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    id,
                    button: MouseButton::Left,
                    ..
                } if id == self.icon_id => action = Some(TrayAction::ShowWindow),
                _ => {}
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == self.show_item_id {
                action = Some(TrayAction::ShowWindow);
            } else if event.id == self.exit_item_id {
                action = Some(TrayAction::ExitApplication);
            }
        }
        action
    }
}

fn create_icon() -> Result<Icon, String> {
    const SIZE: usize = 32;
    let pixels = create_icon_pixels(SIZE);
    Icon::from_rgba(pixels, SIZE as u32, SIZE as u32)
        .map_err(|error| format!("could not create the WinOpt tray bitmap: {error}"))
}

fn create_icon_pixels(size: usize) -> Vec<u8> {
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
                set_pixel(&mut pixels, size, x, y, [105, 20, 45, 255]);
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

fn draw_line(
    pixels: &mut [u8],
    size: usize,
    start: (i32, i32),
    end: (i32, i32),
) {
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
                    [255, 242, 245, 255],
                );
            }
        }
    }
}

fn set_pixel(
    pixels: &mut [u8],
    size: usize,
    x: i32,
    y: i32,
    color: [u8; 4],
) {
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
