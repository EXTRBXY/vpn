using System.Windows;
using NothingVpn.Application.Models;
using NothingVpn.Presentation;

namespace NothingVpn.Desktop.Wpf;

public partial class ProfileEditorWindow : Window
{
    private readonly ProfileViewModel _viewModel;
    private readonly VpnProfile? _existing;
    private readonly ProfileEditorDraft _draft = new();

    public ProfileEditorWindow(ProfileViewModel viewModel, VpnProfile? existing)
    {
        InitializeComponent();
        _viewModel = viewModel;
        _existing = existing;
        Heading.Text = existing is null ? "Добавить профиль" : "Изменить профиль";
        if (existing is not null)
            _draft.Load(existing);
        else
            TryPrefillFromClipboard();
        DataContext = _draft;
        Loaded += (_, _) => (string.IsNullOrWhiteSpace(LinkBox.Text) ? LinkBox : NameBox).Focus();
    }

    private void TryPrefillFromClipboard()
    {
        if (_viewModel is null)
            return;
        try
        {
            var value = System.Windows.Clipboard.GetText().Trim();
            if (value.Length == 0 || !_viewModel.TryParse(value, out var parsed))
                return;
            _draft.LinkText = value;
            _draft.ApplyParsed(parsed);
        }
        catch
        {
            // Буфер обмена может быть недоступен. Это не ошибка формы.
        }
    }

    private void OnParse(object sender, RoutedEventArgs e)
    {
        ClearError();
        try
        {
            var link = _draft.LinkText.Trim();
            if (link.Length == 0)
                throw new InvalidOperationException("Введите VLESS-ссылку.");
            if (!_viewModel.TryParse(link, out var parsed))
                parsed = _viewModel.Parse(link);
            _draft.ApplyParsed(parsed);
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
    }

    private void OnBuild(object sender, RoutedEventArgs e)
    {
        ClearError();
        try
        {
            _draft.LinkText = _draft.BuildLink();
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
    }

    private void OnSave(object sender, RoutedEventArgs e)
    {
        ClearError();
        try
        {
            var link = _draft.BuildLink();
            _draft.LinkText = link;
            if (!_viewModel.TryParse(link, out _))
                _viewModel.Parse(link);
            var name = string.IsNullOrWhiteSpace(_draft.Name) ? null : _draft.Name.Trim();
            _viewModel.Save(_existing, link, name, _draft.Engine);
            DialogResult = true;
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
    }

    private void OnAddHeader(object sender, RoutedEventArgs e) => _draft.AddHeader();

    private void OnRemoveHeader(object sender, RoutedEventArgs e)
    {
        if ((sender as FrameworkElement)?.DataContext is ProfileEditorEntry entry)
            _draft.RemoveHeader(entry);
    }

    private void OnAddExtra(object sender, RoutedEventArgs e) => _draft.AddExtraParameter();

    private void OnRemoveExtra(object sender, RoutedEventArgs e)
    {
        if ((sender as FrameworkElement)?.DataContext is ProfileEditorEntry entry)
            _draft.RemoveExtraParameter(entry);
    }

    private void OnCancel(object sender, RoutedEventArgs e) => DialogResult = false;

    private void ClearError() => ErrorText.Visibility = Visibility.Collapsed;

    private void ShowError(string message)
    {
        ErrorText.Text = message;
        ErrorText.Visibility = Visibility.Visible;
    }
}
