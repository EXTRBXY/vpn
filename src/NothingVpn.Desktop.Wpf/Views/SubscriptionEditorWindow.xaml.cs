using System.Windows;
using NothingVpn.Application.Models;
using NothingVpn.Domain.Subscriptions;

namespace NothingVpn.Desktop.Wpf;

public partial class SubscriptionEditorWindow : Window
{
    private readonly SubscriptionViewModel _viewModel;
    private readonly SubscriptionModel? _existing;

    public SubscriptionEditorWindow(SubscriptionViewModel viewModel, SubscriptionModel? existing)
    {
        InitializeComponent();
        _viewModel = viewModel;
        _existing = existing;
        Heading.Text = existing is null ? "Добавить подписку" : "Изменить подписку";
        if (existing is not null)
        {
            NameBox.Text = existing.Name;
            UrlBox.Text = existing.Url;
            EnabledBox.IsChecked = existing.Enabled;
            SystemProxyBox.IsChecked = existing.UseSystemProxy;
        }
    }

    public string? RefreshId { get; private set; }

    private void OnSave(object sender, RoutedEventArgs e)
    {
        try
        {
            var saved = _viewModel.Save(_existing, NameBox.Text.Trim(), UrlBox.Text.Trim(), EnabledBox.IsChecked == true, SystemProxyBox.IsChecked == true);
            if (_existing is null || !SubscriptionUrlValidator.SameAddress(_existing.Url, saved.Url))
                RefreshId = saved.Id;
            DialogResult = true;
        }
        catch (Exception ex)
        {
            ErrorText.Text = ex is ArgumentException or InvalidOperationException
                ? ex.Message
                : SubscriptionErrorMessages.SaveFailed;
            ErrorText.Visibility = Visibility.Visible;
            ErrorText.BringIntoView();
        }
    }

    private void OnCancel(object sender, RoutedEventArgs e) => DialogResult = false;
}
