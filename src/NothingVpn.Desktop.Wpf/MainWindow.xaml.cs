using System.ComponentModel;
using System.Windows;

namespace NothingVpn.Desktop.Wpf;

public partial class MainWindow : Window
{
    internal bool CloseRequestedDuringStartup { get; private set; }

    public MainWindow()
    {
        InitializeComponent();
        Closing += OnClosing;
        StateChanged += (_, _) =>
        {
            if (WindowState == WindowState.Minimized)
                Hide();
        };
    }

    private void OnClosing(object? sender, CancelEventArgs e)
    {
        if (App.IsExitRequested)
            return;
        e.Cancel = true;
        if (DataContext is not MainViewModel viewModel)
        {
            CloseRequestedDuringStartup = true;
            Hide();
            return;
        }
        if (viewModel.CloseToTray) Hide();
        else viewModel.RequestExit();
    }

    public void BringToFront()
    {
        Show();
        WindowState = WindowState.Normal;
        Activate();
        Topmost = true;
        Topmost = false;
        Focus();
    }
}
