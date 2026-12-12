use druid::{commands, Env, Event, EventCtx, InternalEvent, lens, Menu, MenuItem, Widget, WidgetExt, WindowDesc, WindowId};
use druid::widget::{Controller, Either, Flex, Label, SizedBox, Tabs};
use druid_shell::RawMods;
use crate::*;
use crate::ui::tabs_dynamic_policy::TabsDynamicPolicy;

pub fn new() -> WindowDesc<AppState> {
    let size = (1400.0, 800.0);
    WindowDesc::new(ui())
        .title("Notepad")
        .window_size(size)
        .set_position(windows::primary_screen_center(size))
        .menu(menu)
}

fn ui() -> impl Widget<AppState> {
    let editor = Tabs::for_policy(TabsDynamicPolicy)
        .lens(lens!(AppState, tabs))
        .disabled_if(|state: &AppState, _| state.editing_blocked)
        .controller(BlockEditorInput);
    Flex::column()
        .with_flex_child(editor, 1.0)
        .with_child(Either::new(
            |state: &AppState, _| !state.operation_status.is_empty(),
            Label::dynamic(|state: &AppState, _| state.operation_status.into()).padding(5.0).expand_width(),
            SizedBox::empty(),
        ))
}

struct BlockEditorInput;

impl<W: Widget<AppState>> Controller<AppState, W> for BlockEditorInput {
    fn event(&mut self, child: &mut W, ctx: &mut EventCtx, event: &Event, state: &mut AppState, env: &Env) {
        // Druid TextBox can still handle paste, cut, and routed IME events while disabled.
        if state.editing_blocked && matches!(event,
            Event::MouseDown(_) | Event::MouseUp(_) | Event::KeyDown(_) | Event::Paste(_)
            | Event::Command(_) | Event::ImeStateChange
            | Event::Internal(InternalEvent::TargetedCommand(_) | InternalEvent::RouteImeStateChange(_))
        ) {
            ctx.set_handled();
            return;
        }
        child.event(ctx, event, state, env);
    }
}

fn menu(_id: Option<WindowId>, _state: &AppState, _env: &Env) -> Menu<AppState> {
    Menu::new("Menu")
        .entry(Menu::new("File")
            .entry(MenuItem::new("New file")
                .command(commands::NEW_FILE)
                .hotkey(RawMods::Ctrl, "n"))
            .entry(MenuItem::new("Save all")
                .command(commands::SAVE_FILE)
                .hotkey(RawMods::Ctrl, "s"))
            .entry(MenuItem::new("Backups")
                .command(crate::commands::SHOW_BACKUPS))
            .entry(MenuItem::new("Exit")
                .command(crate::commands::REQUEST_EXIT)))
        .entry(MenuItem::new("About")
            .command(commands::SHOW_ABOUT))
}
