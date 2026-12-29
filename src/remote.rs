//! Solo en las compilaciones de prueba (`--features pruebas`): maneja la app desde fuera.
//! Lee órdenes de `orden.txt` en la carpeta de datos: `mover x y`, `clic x y`,
//! `pulsar x y` (sin soltar hasta `levantar x y`), `escribir texto`, `quieto 1`, `rueda y` o `soltar ruta`. El archivo se borra al cumplirlas.

use egui::{pos2, Event, Modifiers, PointerButton, Pos2, RawInput};
use std::cell::Cell;
use std::time::Duration;

thread_local! {
    static AT: Cell<Option<Pos2>> = const { Cell::new(None) };
    /// Frames que faltan para pulsar y soltar.
    static CLICK: Cell<u8> = const { Cell::new(0) };
    /// El clic es con el botón derecho.
    static RIGHT: Cell<bool> = const { Cell::new(false) };
    /// Sin repintar de más, para medir el consumo real.
    static CALM: Cell<bool> = const { Cell::new(false) };
}

pub fn hook(ctx: &egui::Context, raw: &mut RawInput) {
    if !CALM.get() {
        ctx.request_repaint_after(Duration::from_millis(15));
    }
    let file = crate::config::app_dir().join("orden.txt");
    if CLICK.get() == 0 {
        if let Ok(order) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            let (verb, rest) = order.trim().split_once(' ').unwrap_or_default();
            let mut n = rest.split(' ').filter_map(|n| n.parse::<f32>().ok());
            match verb {
                "mover" | "clic" | "derecho" => {
                    RIGHT.set(verb == "derecho");
                    AT.set(n.next().zip(n.next()).map(|(x, y)| pos2(x, y)));
                    CLICK.set(if verb == "mover" { 0 } else { 3 });
                }
                "pulsar" | "levantar" => {
                    let at = n.next().zip(n.next()).map(|(x, y)| pos2(x, y));
                    AT.set(at);
                    if let Some(pos) = at {
                        raw.events.push(Event::PointerMoved(pos));
                        raw.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: verb == "pulsar", modifiers: Modifiers::NONE });
                        return;
                    }
                }
                "quieto" => {
                    CALM.set(rest == "1");
                    AT.set(None);
                }
                "rueda" => raw.events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, n.next().unwrap_or(0.0)),
                    modifiers: Modifiers::NONE,
                }),
                "escribir" => raw.events.push(Event::Text(rest.into())),
                "soltar" => raw.dropped_files.push(egui::DroppedFile { path: Some(rest.into()), ..Default::default() }),
                _ => {}
            }
        }
    }
    let Some(pos) = AT.get() else { return };
    raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. }));
    raw.events.push(Event::PointerMoved(pos));
    let step = CLICK.get();
    if step == 2 || step == 1 {
        let button = if RIGHT.get() { PointerButton::Secondary } else { PointerButton::Primary };
        raw.events.push(Event::PointerButton { pos, button, pressed: step == 2, modifiers: Modifiers::NONE });
    }
    CLICK.set(step.saturating_sub(1));
}
