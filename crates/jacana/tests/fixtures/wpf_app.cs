// What `gtk4_app.py` shows, drawn by WPF: a window with a button that says what the pointer last
// did to it, and a text field. C# 5, which the compiler that comes with Windows understands.
using System;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;

static class App
{
    [STAThread]
    static void Main()
    {
        var status = new TextBlock { Text = "idle", Margin = new Thickness(8) };
        var button = new Button { Content = "Go", Height = 40 };
        button.MouseEnter += (sender, e) => status.Text = "hovered";
        button.PreviewMouseDown += (sender, e) =>
        {
            if (e.ChangedButton == MouseButton.Right) status.Text = "right-clicked";
            else status.Text = e.ClickCount == 2 ? "double-clicked" : "clicked";
        };
        var field = new TextBox { Margin = new Thickness(8) };
        AutomationProperties.SetAutomationId(field, "field");
        field.TextChanged += (sender, e) => status.Text = field.Text;

        var panel = new StackPanel();
        panel.Children.Add(button);
        panel.Children.Add(status);
        panel.Children.Add(field);
        new Application().Run(new Window
        {
            Title = "Conformance",
            Content = panel,
            Width = 300,
            Height = 200
        });
    }
}
