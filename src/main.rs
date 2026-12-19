use iced::widget::{center, column, text};
use iced::{Element, Size, Theme};

fn main() -> iced::Result {
    iced::application(App::default, App::update, App::view)
        .title("Cornix Health")
        .theme(Theme::TokyoNight)
        .window_size(Size::new(360.0, 220.0))
        .run()
}

#[derive(Default)]
struct App;

#[derive(Debug, Clone, Copy)]
enum Message {}

impl App {
    fn update(&mut self, _message: Message) {}

    fn view(&self) -> Element<'_, Message> {
        center(
            column![
                text("Cornix Health").size(24),
                text("Initializing monitor...").size(14),
            ]
            .spacing(8),
        )
        .into()
    }
}
