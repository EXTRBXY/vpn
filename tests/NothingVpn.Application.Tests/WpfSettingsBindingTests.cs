using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Threading;
using NothingVpn.Domain.Models;
using NothingVpn.Domain.Policies;
using NothingVpn.Desktop.Wpf;
using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Infrastructure.Diagnostics;
using DataGrid = System.Windows.Controls.DataGrid;
using NothingVpn.Infrastructure.Ports;
using NothingVpn.Presentation;
using Button = System.Windows.Controls.Button;
using ButtonBase = System.Windows.Controls.Primitives.ButtonBase;
using ComboBox = System.Windows.Controls.ComboBox;
using ListBox = System.Windows.Controls.ListBox;
using TextBox = System.Windows.Controls.TextBox;

namespace NothingVpn.Application.Tests;

public sealed class WpfSettingsBindingTests
{
    [Fact]
    public void SettingsView_SelectionDeletionEditingAndSaving_UpdateActualBindings()
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try
            {
                var app = new System.Windows.Application();
                SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext());
                app.Resources.MergedDictionaries.Add(new ResourceDictionary
                {
                    Source = new Uri("/NothingVpn.Desktop.Wpf;component/Themes/Theme.xaml", UriKind.Relative)
                });
                var h = new SettingsViewModelTests.Harness();
                var vm = h.Create();
                var view = new SettingsView { DataContext = vm };
                view.Measure(new System.Windows.Size(850, 700));
                view.Arrange(new Rect(0, 0, 850, 700));
                Pump(view);

                var domainInput = Descendants<TextBox>(view).Single(x =>
                    x.GetBindingExpression(TextBox.TextProperty)?.ParentBinding.Path.Path == nameof(ExceptionsSettingsViewModel.NewDomain));
                domainInput.Text = "hitmos.fm";
                Pump(view);
                Descendants<Button>(view).Single(x => ReferenceEquals(x.Command, vm.Exceptions.AddCommand)).Command.Execute(null);
                Pump(view);
                Assert.Equal("hitmos.fm", Assert.Single(vm.Exceptions.Entries).Domain);
                var exceptionsGrid = Descendants<DataGrid>(view).Single(x => ReferenceEquals(x.ItemsSource, vm.Exceptions.Entries));
                exceptionsGrid.SelectedIndex = 0;
                Pump(view);
                Assert.Same(vm.Exceptions.Entries[0], vm.Exceptions.SelectedEntry);
                var enabledBox = Descendants<System.Windows.Controls.CheckBox>(exceptionsGrid).Single(x =>
                    x.GetBindingExpression(ToggleButton.IsCheckedProperty)?.ParentBinding.Path.Path == "Enabled");
                enabledBox.IsChecked = false;
                Pump(view);
                Assert.False(vm.Exceptions.Entries[0].Enabled);
                var subdomainsBox = Descendants<System.Windows.Controls.CheckBox>(exceptionsGrid).Single(x =>
                    x.GetBindingExpression(ToggleButton.IsCheckedProperty)?.ParentBinding.Path.Path == "IncludeSubdomains");
                subdomainsBox.IsChecked = false;
                Pump(view);
                Assert.False(vm.Exceptions.Entries[0].IncludeSubdomains);
                Descendants<Button>(view).Single(x => ReferenceEquals(x.Command, vm.Exceptions.RemoveCommand)).Command.Execute(null);
                Pump(view);
                Assert.Empty(vm.Exceptions.Entries);

                var list = Descendants<ListBox>(view).Single(x => ReferenceEquals(x.ItemsSource, vm.Apps.TunApps));
                list.SelectedIndex = 1;
                Pump(view);
                Assert.Same(vm.Apps.TunApps[1], vm.Apps.SelectedTunApp);
                var remove = Descendants<Button>(view).Single(x => Equals(x.Content, "Удалить") && x.GetBindingExpression(UIElement.IsEnabledProperty)?.ParentBinding.Path.Path == nameof(TunAppsSettingsViewModel.CanRemoveTunApp));
                remove.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Pump(view);
                Assert.Equal(2, list.Items.Count);
                Assert.DoesNotContain(vm.Apps.TunApps, x => x.Path.EndsWith("two.exe"));
                Assert.Same(vm.Apps.SelectedTunApp, list.SelectedItem);

                var mtu = Descendants<TextBox>(view).Single(x => x.GetBindingExpression(TextBox.TextProperty)?.ParentBinding.Path.Path == nameof(TunSettingsViewModel.MtuText));
                mtu.Text = "invalid";
                Pump(view);
                Assert.Equal("invalid", vm.Tun.MtuText);
                vm.SaveCommand.Execute(null);
                Assert.Equal(0, h.Store.SaveCalls);
                mtu.Text = "1400";

                var grid = Descendants<DataGrid>(view).First(x => ReferenceEquals(x.ItemsSource, vm.RuleSets.BuiltinRuleSets));
                Assert.False(grid.CanUserDeleteRows);
                grid.UpdateLayout();
                var actions = Descendants<ComboBox>(grid).Where(x => x.GetBindingExpression(Selector.SelectedValueProperty)?.ParentBinding.Path.Path == "Action").ToArray();
                Assert.Equal(2, actions.Length);
                actions[0].SelectedValue = RuleSetAction.Block;
                Pump(view);
                Assert.Equal("block", vm.RuleSets.BuiltinRuleSets[0].Action.ToValue());
                Assert.Equal("direct", vm.RuleSets.BuiltinRuleSets[1].Action.ToValue());

                TextBox XmuxBox(string path) => Descendants<TextBox>(view).Single(x =>
                    x.GetBindingExpression(TextBox.TextProperty)?.ParentBinding.Path.Path == path
                    && ReferenceEquals(x.DataContext, vm.Xray));
                XmuxBox(nameof(XraySettingsViewModel.MaxConcurrency)).Text = "0";
                XmuxBox(nameof(XraySettingsViewModel.MaxConnections)).Text = " 4 ";
                Pump(view);

                var save = Descendants<Button>(view).Single(x => Equals(x.Content, "Сохранить все настройки"));
                save.Command.Execute(null);
                Pump(view);
                Assert.Equal(1, h.Store.SaveCalls);
                Assert.Equal(1400, h.Store.State.TunMtu);
                Assert.Equal("0", h.Store.State.XhttpXmuxMaxConcurrency);
                Assert.Equal("4", h.Store.State.XhttpXmuxMaxConnections);

                XmuxBox(nameof(XraySettingsViewModel.MaxConcurrency)).Text = "16";
                Pump(view);
                save.Command.Execute(null);
                Pump(view);
                Assert.Equal(1, h.Store.SaveCalls);
                Descendants<Button>(view).Single(x => ReferenceEquals(x.Command, vm.Xray.ResetCommand)).Command.Execute(null);
                Pump(view);
                Assert.Equal(XhttpPolicy.DefaultXmuxMaxConcurrency, XmuxBox(nameof(XraySettingsViewModel.MaxConcurrency)).Text);
                Assert.Equal(XhttpPolicy.DefaultXmuxMaxConnections, XmuxBox(nameof(XraySettingsViewModel.MaxConnections)).Text);
                Assert.Equal(2, list.Items.Count);
                Assert.Equal("block", h.Store.State.UserRuleSets[0].Action.ToValue());
                CheckHomeScreenBindings(h);
                CheckBuiltinRuleSetDownloads();
                CheckSettingsWheelScrolling();
                CheckViewsLoad();
                CheckDiagnosticsLevelFilter();
                WpfThemeChecks.Check();
                app.Shutdown();
            }
            catch (Exception ex) { failure = ex; }
        }) { IsBackground = true };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.True(thread.Join(TimeSpan.FromSeconds(30)), "WPF binding test timed out.");
        if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
    }

    private static void CheckSettingsWheelScrolling()
    {
        var vm = new SettingsViewModelTests.Harness().Create();
        var view = new SettingsView { DataContext = vm };
        view.Measure(new System.Windows.Size(850, 700));
        view.Arrange(new Rect(0, 0, 850, 700));
        Pump(view);
        var page = (ScrollViewer)view.FindName("SettingsScroll");
        var list = Descendants<ListBox>(view).Single(x => ReferenceEquals(x.ItemsSource, vm.Apps.TunApps));
        var inner = Descendants<ScrollViewer>(list).Single();
        list.SelectedIndex = 1;
        list.BringIntoView();
        Pump(view);
        Assert.True(page.ScrollableHeight > 0);
        Assert.Equal(0, inner.ScrollableHeight);
        var before = page.VerticalOffset;
        Wheel(-120);
        Assert.True(page.VerticalOffset > before, "The page must scroll down over a short app list.");
        before = page.VerticalOffset;
        Wheel(120);
        Assert.True(page.VerticalOffset < before, "The page must scroll up over a short app list.");
        Assert.Same(vm.Apps.TunApps[1], vm.Apps.SelectedTunApp);

        for (var i = 0; i < 30; i++) vm.Apps.TunApps.Add(TunAppListItem.FromPath($@"C:\Apps\scroll-{i}.exe"));
        Pump(view);
        Assert.True(inner.ScrollableHeight > 0);
        inner.ScrollToTop();
        Pump(view);
        before = page.VerticalOffset;
        Wheel(-120);
        Assert.True(inner.VerticalOffset > 0, "A long list must retain its own scrolling.");
        Assert.Equal(before, page.VerticalOffset);

        inner.ScrollToBottom();
        Pump(view);
        before = page.VerticalOffset;
        Wheel(-120);
        Assert.True(page.VerticalOffset > before, "At the list's bottom, wheel input must reach the page.");
        inner.ScrollToTop();
        Pump(view);
        before = page.VerticalOffset;
        Wheel(120);
        Assert.True(page.VerticalOffset < before, "At the list's top, wheel input must reach the page.");

        void Wheel(int delta)
        {
            var source = Descendants<TextBlock>(list).First();
            var args = new System.Windows.Input.MouseWheelEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, delta)
            {
                RoutedEvent = System.Windows.Input.Mouse.PreviewMouseWheelEvent
            };
            source.RaiseEvent(args);
            if (!args.Handled)
            {
                args.RoutedEvent = System.Windows.Input.Mouse.MouseWheelEvent;
                source.RaiseEvent(args);
            }
            Pump(view);
        }
    }

    private static void CheckBuiltinRuleSetDownloads()
    {
        var h = new SettingsViewModelTests.Harness();
        h.Files.FileExists = false;
        h.Store.State.UserRuleSets[0].Enabled = false;
        var vm = h.Create();
        var view = new SettingsView { DataContext = vm };
        view.Measure(new System.Windows.Size(850, 700));
        view.Arrange(new Rect(0, 0, 850, 700));
        Pump(view);
        var grid = Descendants<DataGrid>(view).Single(x => ReferenceEquals(x.ItemsSource, vm.RuleSets.BuiltinRuleSets));
        var checkbox = Descendants<System.Windows.Controls.CheckBox>(grid).First();
        checkbox.SetCurrentValue(ToggleButton.IsCheckedProperty, true);
        checkbox.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
        Pump(view);
        Assert.Single(h.Files.Downloads);
        Assert.False(h.Files.ConditionalRequest);
        Assert.False(vm.RuleSets.BuiltinRuleSets[0].Enabled);
        Assert.False(vm.SaveCommand.CanExecute(null));
        h.Files.FileExists = true;
        h.Files.Download.SetResult(new RuleSetDownloadResult(true, false, "download-etag", null));
        Assert.True(SpinWait.SpinUntil(() => { Pump(view); return vm.RuleSets.CanEditRuleSets; }, TimeSpan.FromSeconds(5)));
        Assert.True(vm.RuleSets.BuiltinRuleSets[0].Enabled);
        Assert.True(Descendants<System.Windows.Controls.CheckBox>(grid).First().IsChecked);
        Assert.Equal("download-etag", vm.RuleSets.BuiltinRuleSets[0].RemoteEtag);
        vm.SaveCommand.Execute(null);
        Assert.True(h.Create().RuleSets.BuiltinRuleSets[0].Enabled);

        grid.SelectedIndex = 0;
        grid.CurrentCell = new DataGridCellInfo(grid.Items[0], grid.Columns[1]);
        grid.BeginEdit(); // A name cell may still be editing when the download button is used.
        Pump(view);
        var download = Descendants<Button>(view).Single(x => Equals(x.Content, "Скачать или обновить"));
        Assert.True(download.IsEnabled);
        download.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
        Assert.True(SpinWait.SpinUntil(() => { Pump(view); return vm.RuleSets.CanEditRuleSets; }, TimeSpan.FromSeconds(5)));
        Assert.Equal(2, h.Files.Downloads.Count);
        Assert.True(h.Files.ConditionalRequest);
        Assert.Contains("обновлён", vm.Message);

        var failed = new SettingsViewModelTests.Harness();
        failed.Files.FileExists = false;
        failed.Store.State.UserRuleSets[0].Enabled = false;
        failed.Files.Download.SetResult(new RuleSetDownloadResult(false, false, null, "HTTP 503"));
        var failedVm = failed.Create();
        view.DataContext = failedVm;
        Pump(view);
        grid = Descendants<DataGrid>(view).Single(x => ReferenceEquals(x.ItemsSource, failedVm.RuleSets.BuiltinRuleSets));
        checkbox = Descendants<System.Windows.Controls.CheckBox>(grid).First();
        checkbox.SetCurrentValue(ToggleButton.IsCheckedProperty, true);
        checkbox.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
        Pump(view);
        Assert.Single(failed.Files.Downloads);
        Assert.False(checkbox.IsChecked);
        Assert.False(failedVm.RuleSets.BuiltinRuleSets[0].Enabled);
        Assert.Contains("HTTP 503", failedVm.Message);
    }

    private static void CheckHomeScreenBindings(SettingsViewModelTests.Harness h)
    {
        var screen = new FakeScreen(h);
        var connection = new FakeConnection();
        var settings = h.Create();
        var profiles = new ProfileViewModel(new FakeProfiles(screen), new SubscriptionViewModel(new EmptySubscriptions()));
        var main = new MainViewModel(screen, connection, profiles, settings, null!, new EmptyLog(), () => { });
        var window = new MainWindow();
        WpfThemeChecks.Capture(window, "main-loading");
        window.DataContext = main;
        Assert.Same(main, window.DataContext);
        WpfThemeChecks.Capture(window, "main-home");
        Assert.Empty(Descendants<ProfilesView>((DependencyObject)window.Content));
        Assert.Empty(profiles.Profiles);
        Assert.Empty(Descendants<SettingsView>((DependencyObject)window.Content));
        Assert.Empty(Descendants<DiagnosticsView>((DependencyObject)window.Content));
        connection.SetRunning(true);
        Assert.True(main.IsConnected);
        WpfThemeChecks.Capture(window, "main-connected");
        connection.SetRunning(false);
        main.ShowProfilesCommand.Execute(null);
        Assert.Equal("p1", Assert.Single(profiles.Profiles).Profile.Id);
        WpfThemeChecks.Capture(window, "main-profiles");
        Assert.Single(Descendants<ProfilesView>((DependencyObject)window.Content));
        main.ShowSettingsCommand.Execute(null);
        WpfThemeChecks.Capture(window, "main-settings");
        var settingsView = Descendants<SettingsView>((DependencyObject)window.Content).Single();
        var settingsScroll = (ScrollViewer)settingsView.FindName("SettingsScroll");
        settingsScroll.ScrollToEnd();
        Pump(settingsView);
        WpfThemeChecks.Capture(window, "main-settings-rules");
        settingsScroll.ScrollToHome();
        main.ShowDiagnosticsCommand.Execute(null);
        WpfThemeChecks.Capture(window, "main-diagnostics");
        Assert.Single(Descendants<DiagnosticsView>((DependencyObject)window.Content));
        main.ShowHomeCommand.Execute(null);
        var combo = new ComboBox { DataContext = main };
        combo.SetBinding(ItemsControl.ItemsSourceProperty, new System.Windows.Data.Binding(nameof(MainViewModel.Profiles)));
        combo.SetBinding(Selector.SelectedItemProperty, new System.Windows.Data.Binding(nameof(MainViewModel.SelectedProfile)) { Mode = System.Windows.Data.BindingMode.TwoWay });
        Pump(combo);
        screen.SelectedIds.Clear();
        settings.SaveCommand.Execute(null); // Triggers a refresh of the bound home list.
        Pump(combo);
        Assert.Empty(screen.SelectedIds);
        Assert.Equal("p1", main.SelectedProfile?.Id);
        Assert.Same(main.SelectedProfile, combo.SelectedItem);

        main.ShowSettingsCommand.Execute(null);
        settings.Tun.InterfaceName = "Keep draft";
        main.ShowHomeCommand.Execute(null);
        main.ShowSettingsCommand.Execute(null);
        Assert.Equal("Keep draft", settings.Tun.InterfaceName);
        Assert.Same(settingsView, Descendants<SettingsView>((DependencyObject)window.Content).Single());
        main.ShowHomeCommand.Execute(null);

        main.ApplyStartupAsync(StartupOptions.Parse(["--start", "--profile", "gone"])).GetAwaiter().GetResult();
        Assert.Equal(0, connection.Starts);
        Assert.Contains("не найден", main.ErrorMessage);
        main.ApplyStartupAsync(StartupOptions.Parse(["--start", "--profile"])).GetAwaiter().GetResult();
        Assert.Equal(0, connection.Starts);
        var start = main.ConnectFromTrayAsync();
        Assert.False(main.CanEdit);
        Assert.False(main.ToggleConnectionCommand.CanExecute(null));
        main.ConnectFromTrayAsync().GetAwaiter().GetResult();
        Assert.Equal(1, connection.Starts);
        var exit = main.StopForExitAsync();
        Assert.False(exit.IsCompleted);
        connection.CompleteStart();
        Assert.True(SpinWait.SpinUntil(() =>
        {
            Pump(combo);
            return start.IsCompleted && exit.IsCompleted;
        }, TimeSpan.FromSeconds(5)));
        start.GetAwaiter().GetResult();
        exit.GetAwaiter().GetResult();
        Assert.Equal(1, connection.Stops);
        Assert.False(connection.IsRunning);
        Assert.True(main.CanEdit);

        screen.SelectionRequired = true;
        profiles.SubscriptionManager.ReloadAfterExternalRefresh();
        Pump(combo);
        Assert.Null(main.SelectedProfile);
        Assert.False(main.CanStart);
        Assert.Contains("Выберите другой профиль", main.ErrorMessage);
        main.ConnectFromTrayAsync().GetAwaiter().GetResult();
        Assert.Equal(1, connection.Starts);
        main.SelectedProfile = screen.Profile;
        Assert.True(main.CanStart);
        Assert.Null(main.ErrorMessage);
    }

    private static void CheckViewsLoad()
    {
        // Переформатированная разметка остальных окон должна загружаться из BAML.
        Assert.NotNull(new DiagnosticsView().Content);
        var subscriptions = new SubscriptionViewModel(new EmptySubscriptions(new()
        {
            Id = "demo", Name = "Личная подписка", Url = "https://example.org/subscription", Enabled = true,
            LastSyncUtc = DateTimeOffset.UtcNow.AddHours(-2),
            UserInfo = new() { Upload = 1L << 30, Download = 9L << 30, Total = 100L << 30, ExpireUtc = DateTimeOffset.UtcNow.AddDays(28), ExpirationKnown = true }
        }));
        subscriptions.Selected = subscriptions.Items[0];
        Window[] windows =
        [
            new TunAppPickerWindow(),
            new SubscriptionsWindow(subscriptions),
            new SubscriptionEditorWindow(subscriptions, subscriptions.Selected.Model),
            new ProfileEditorWindow(null!, new VpnProfile { Id = "demo", Name = "Основной профиль", Host = "node.example.org", Uuid = "11111111-2222-3333-4444-555555555555", Type = "tcp", Security = "tls" }),
            new ReleaseChangelogWindow(new("1.0.0", "Что нового", "Версия 1.0.0", string.Join(Environment.NewLine, Enumerable.Repeat("Изменения приложения: улучшены оформление, отступы и читаемость интерфейса.", 30)), false)),
            new ReleaseChangelogWindow(ReleaseChangelog.Failed("1.0.0"))
        ];
        string[] names = ["app-picker", "subscriptions", "subscription-editor", "profile-editor", "changelog", "changelog-error"];
        for (var i = 0; i < windows.Length; i++)
        {
            Assert.NotNull(windows[i].Content);
            if (windows[i].FindName("ErrorText") is TextBlock error)
            {
                error.Text = "Пример сообщения об ошибке. Проверьте введённые данные и повторите сохранение.";
                error.Visibility = Visibility.Visible;
            }
            WpfThemeChecks.Capture(windows[i], names[i]);
            windows[i].Close();
        }
    }

    /// <summary>Фильтр уровня в «Диагностике»: по умолчанию «Информация», меняется комбобоксом, «Сохранить» — весь журнал.</summary>
    private static void CheckDiagnosticsLevelFilter()
    {
        var log = new LogPort(new InMemoryLogStore());
        log.Append(LogLevel.Debug, "sing-box", "debug line");
        log.Append(LogLevel.Info, AppLogSources.App, "info line");
        log.Append(LogLevel.Error, AppLogSources.App, "error line");
        var vm = new DiagnosticsViewModel(new NoDiagnostics(), log, () => ConnectionMode.Proxy, () => false);

        Assert.Equal(LogLevel.Info, vm.MinLevel);
        Assert.False(vm.PersistentLoggingEnabled);
        Assert.Equal("Сохранение журнала между подключениями выключено.", vm.PersistentLogInfo);
        Assert.DoesNotContain("debug line", vm.LogText);
        Assert.Contains("info line", vm.LogText);
        vm.SetVisible(false);
        log.Append(LogLevel.Info, AppLogSources.App, "hidden line");
        Assert.DoesNotContain("hidden line", vm.LogText);
        vm.SetVisible(true);
        Assert.Contains("hidden line", vm.LogText);
        vm.SetVisible(false);

        var view = new DiagnosticsView { DataContext = vm };
        view.Measure(new System.Windows.Size(850, 700));
        view.Arrange(new Rect(0, 0, 850, 700));
        Pump(view);
        var persist = Descendants<System.Windows.Controls.CheckBox>(view).Single(x =>
            x.GetBindingExpression(ToggleButton.IsCheckedProperty)?.ParentBinding.Path.Path == nameof(DiagnosticsViewModel.PersistentLoggingEnabled));
        Assert.False(persist.IsChecked);
        var filter = Descendants<ComboBox>(view).Single(x =>
            x.GetBindingExpression(Selector.SelectedValueProperty)?.ParentBinding.Path.Path == nameof(DiagnosticsViewModel.MinLevel));
        Assert.Equal(4, filter.Items.Count);
        Assert.Equal(LogLevel.Info, filter.SelectedValue);

        filter.SelectedValue = LogLevel.Error;
        Pump(view);
        Assert.Equal(LogLevel.Error, vm.MinLevel);
        Assert.DoesNotContain("info line", vm.LogText);
        Assert.Contains("error line", vm.LogText);
        var text = Descendants<TextBox>(view).Single(x => x.GetBindingExpression(TextBox.TextProperty)?.ParentBinding.Path.Path == nameof(DiagnosticsViewModel.LogText));
        Assert.Equal(vm.LogText, text.Text);

        filter.SelectedValue = LogLevel.Trace;
        Pump(view);
        Assert.Contains("debug line", vm.LogText);

        filter.SelectedValue = LogLevel.Error;
        Pump(view);
        var full = vm.FullLogText();
        Assert.Contains("debug line", full);
        var path = Path.Combine(Path.GetTempPath(), $"nothingvpn-log-{Guid.NewGuid():N}.txt");
        try
        {
            vm.SaveFullLog(path, full);
            Assert.Equal(full, File.ReadAllText(path));
            Assert.Contains($"[app/ui] Журнал сохранён в файл {Path.GetFileName(path)}.", vm.FullLogText());
        }
        finally
        {
            File.Delete(path);
        }

        var dir = Path.Combine(Path.GetTempPath(), "nothingvpn-ui-log-" + Guid.NewGuid().ToString("N"));
        var archive = new PersistentLogArchive(dir);
        try
        {
            var logged = new LogPort(new InMemoryLogStore(), archive);
            var persisted = new DiagnosticsViewModel(new NoDiagnostics(), logged, () => ConnectionMode.Proxy, () => false);
            Assert.False(persisted.PersistentLoggingEnabled);
            Assert.StartsWith("Выключено.", persisted.PersistentLogInfo, StringComparison.Ordinal);
            Assert.Contains(dir, persisted.PersistentLogInfo, StringComparison.Ordinal);
            persisted.PersistentLoggingEnabled = true;
            Assert.True(archive.Enabled);
            Assert.StartsWith("Журнал пишется в", persisted.PersistentLogInfo, StringComparison.Ordinal);
            persisted.PersistentLoggingEnabled = false;
            Assert.False(archive.Enabled);
            Assert.StartsWith("Выключено.", persisted.PersistentLogInfo, StringComparison.Ordinal);
        }
        finally
        {
            archive.Dispose();
            if (Directory.Exists(dir))
                Directory.Delete(dir, true);
        }
    }

    private sealed class NoDiagnostics : IConnectionDiagnosticController
    {
        public Task<ConnectionDiagnosticResult> RunAsync(
            ConnectionMode connectionMode,
            bool isRunning,
            CancellationToken cancellationToken = default) =>
            throw new NotSupportedException();
    }

    private sealed class FakeScreen(SettingsViewModelTests.Harness h) : IConnectionScreenController
    {
        public VpnProfile Profile { get; } = new() { Id = "p1", Name = "Test" };
        public List<string?> SelectedIds { get; } = [];
        public bool SelectionRequired { get; set; }
        public ConnectionScreenSnapshot Load()
        {
            var state = h.Settings.GetState();
            state.ProfileSelectionRequired = SelectionRequired;
            return new(state, [Profile], SelectionRequired ? null : Profile);
        }
        public void Save(AppStateModel state) => throw new NotSupportedException();
        public void SelectProfile(AppStateModel state, string? profileId)
        {
            SelectedIds.Add(profileId);
            if (profileId is not null)
                state.ProfileSelectionRequired = SelectionRequired = false;
        }
        public void SelectMode(AppStateModel state, ConnectionMode mode) => h.Settings.UpdateMode(mode);
    }

    private sealed class FakeConnection : IConnectionController
    {
        public event EventHandler<bool>? ConnectionStateChanged;
        private readonly TaskCompletionSource<ConnectionStartOutcome> _start = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public bool IsRunning { get; private set; }
        public bool IsAdministrator => false;
        public int Starts { get; private set; }
        public int Stops { get; private set; }
        public VpnConnectionStatus GetStatus() => new() { IsRunning = IsRunning };
        public Task<ConnectionStartOutcome> StartAsync(string profileId, CancellationToken cancellationToken = default) { Starts++; return _start.Task; }
        public void SetRunning(bool running) { IsRunning = running; ConnectionStateChanged?.Invoke(this, running); }
        public void CompleteStart() { SetRunning(true); _start.SetResult(new ConnectionStartOutcome(true)); }
        public Task StopAsync(CancellationToken cancellationToken = default) { Stops++; IsRunning = false; ConnectionStateChanged?.Invoke(this, false); return Task.CompletedTask; }
    }

    private sealed class FakeProfiles(FakeScreen screen) : IProfileManagementController
    {
        public ProfileManagementSnapshot Load() => new([screen.Profile], "p1", null);
        public bool TryParse(string link, out VpnProfile profile) => throw new NotSupportedException();
        public VpnProfile Add(string link, string? nameOverride, OutboundEngine engine) => throw new NotSupportedException();
        public VpnProfile Edit(string existingProfileId, string link, string? nameOverride, OutboundEngine engine) => throw new NotSupportedException();
        public ProfileManagementSnapshot Delete(string profileId, string? subscriptionId = null) => throw new NotSupportedException();
    }

    private sealed class EmptyLog : ILogPort
    {
        public int Version => 0;
        public string SnapshotText(LogLevel minLevel) => string.Empty;
        public string? TryGetLatestMessage(LogLevel minLevel) => null;
        public void Append(LogLevel level, string source, string message) { }
        public void Clear() { }
    }

    private sealed class EmptySubscriptions(SubscriptionModel? sample = null) : ISubscriptionManagementController
    {
        public IReadOnlyList<SubscriptionModel> Load() => sample is null ? [] : [sample];
        public IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadProfileSources() => new Dictionary<string, IReadOnlyList<string?>>();
        public SubscriptionModel Save(string? id, string name, string url, bool enabled, bool useSystemProxy = false) => throw new NotSupportedException();
        public void Delete(string id) => throw new NotSupportedException();
        public Task<SubscriptionRefreshResult> RefreshAsync(string id, CancellationToken cancellationToken = default) => throw new NotSupportedException();
        public Task<IReadOnlyList<SubscriptionRefreshResult>> RefreshAllAsync(IEnumerable<string> ids, CancellationToken cancellationToken = default) => throw new NotSupportedException();
    }

    private static void Pump(FrameworkElement view)
    {
        view.UpdateLayout();
        view.Dispatcher.Invoke(() => { }, DispatcherPriority.ContextIdle);
    }

    private static IEnumerable<T> Descendants<T>(DependencyObject parent) where T : DependencyObject
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is T found) yield return found;
            foreach (var descendant in Descendants<T>(child)) yield return descendant;
        }
    }
}

