use iced::border::Radius;
use iced::widget::{button, column, container, row, text};
use iced::{Border, Color, Element, Font, Length, Theme};

const PAPER: Color = Color::from_rgb(0.965, 0.957, 0.941); // #f6f4f0
const SHEET: Color = Color::from_rgb(0.984, 0.980, 0.969); // #fbfaf7
const BADGE: Color = Color::from_rgb(0.922, 0.906, 0.875); // #ebe7df
const BORDER: Color = Color::from_rgb(0.871, 0.855, 0.824); // #dedad2
const INK: Color = Color::from_rgb(0.114, 0.106, 0.094); // #1d1b18
const INK_MUTED: Color = Color::from_rgb(0.420, 0.396, 0.361); // #6b655c
const TERRACOTTA: Color = Color::from_rgb(0.761, 0.271, 0.094); // #c24518

#[derive(Debug, Clone)]
enum Message {
    Increment,
    Reset,
}

fn update(count: &mut u64, message: Message) {
    match message {
        Message::Increment => *count = count.saturating_add(1),
        Message::Reset => *count = 0,
    }
}

fn view(count: &u64) -> Element<'_, Message> {
    let badge = container(
        text(if *count == 0 { "idle" } else { "active" })
            .size(11)
            .font(Font::MONOSPACE)
            .color(INK_MUTED),
    )
    .padding([3, 8])
    .style(|_| container::Style {
        background: Some(BADGE.into()),
        border: Border {
            radius: Radius::from(4.0),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let header = row![
        text("Counter").size(18).color(INK).width(Length::Fill),
        badge
    ]
    .align_y(iced::Alignment::Center);

    let sheet = container(
        column![
            text("Current count").size(12).color(INK_MUTED),
            text(count.to_string())
                .size(40)
                .font(Font::MONOSPACE)
                .color(INK)
        ]
        .spacing(6),
    )
    .padding(20)
    .width(Length::Fill)
    .style(|_| container::Style {
        background: Some(SHEET.into()),
        border: Border {
            color: BORDER,
            width: 1.0,
            radius: Radius::from(6.0),
        },
        ..container::Style::default()
    });

    let increment = button(text("Increment").center())
        .width(Length::Fill)
        .padding([10, 14])
        .on_press(Message::Increment);

    let reset = button(text("Reset").center())
        .padding([10, 14])
        .style(button::secondary)
        .on_press_maybe((*count > 0).then_some(Message::Reset));

    container(column![header, sheet, row![increment, reset].spacing(10)].spacing(16))
        .padding(24)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn workbench_theme(_: &u64) -> Theme {
    Theme::custom(
        "Workbench",
        iced::theme::Palette {
            background: PAPER,
            text: INK,
            primary: TERRACOTTA,
            success: Color::from_rgb(0.184, 0.435, 0.306),
            warning: Color::from_rgb(0.631, 0.384, 0.027),
            danger: Color::from_rgb(0.725, 0.110, 0.110),
        },
    )
}

fn main() -> iced::Result {
    iced::application(u64::default, update, view)
        .title("Counter")
        .window_size((360.0, 260.0))
        .theme(workbench_theme)
        .run()
}
