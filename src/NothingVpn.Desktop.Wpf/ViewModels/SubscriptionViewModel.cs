using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using NothingVpn.Application.Models;
using NothingVpn.Presentation;

namespace NothingVpn.Desktop.Wpf;

public sealed class SubscriptionViewModel : INotifyPropertyChanged
{
    private readonly ISubscriptionManagementController _controller;
    private SubscriptionItemViewModel? _selected;
    private bool _busy;
    private CancellationTokenSource? _refreshCancellation;

    public SubscriptionViewModel(ISubscriptionManagementController controller)
    {
        _controller = controller;
        Reload();
    }

    public event PropertyChangedEventHandler? PropertyChanged;
    public event EventHandler? ProfilesChanged;
    public ObservableCollection<SubscriptionItemViewModel> Items { get; } = [];
    public SubscriptionItemViewModel? Selected
    {
        get => _selected;
        set { _selected = value; OnPropertyChanged(); OnPropertyChanged(nameof(HasSelection)); }
    }
    public bool HasSelection => Selected is not null && !Busy;
    public bool Busy
    {
        get => _busy;
        private set { _busy = value; OnPropertyChanged(); OnPropertyChanged(nameof(HasSelection)); OnPropertyChanged(nameof(CanInteract)); }
    }
    public bool CanInteract => !Busy;

    public void Reload(string? preferredId = null)
    {
        var selectedId = preferredId ?? Selected?.Model.Id;
        var counts = LoadProfileSources().Values.SelectMany(sources => sources).OfType<string>()
            .GroupBy(id => id, StringComparer.OrdinalIgnoreCase)
            .ToDictionary(group => group.Key, group => group.Count(), StringComparer.OrdinalIgnoreCase);
        var subscriptions = _controller.Load();
        Items.Clear();
        foreach (var item in subscriptions) Items.Add(new SubscriptionItemViewModel(item, counts.GetValueOrDefault(item.Id)));
        Selected = Items.FirstOrDefault(x => string.Equals(x.Model.Id, selectedId, StringComparison.OrdinalIgnoreCase));
    }

    public IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadProfileSources() => _controller.LoadProfileSources();

    public string DescribeSources(IReadOnlyList<string?> ids) => string.Join(", ", ids.Select(id => id is null ? "Вручную" :
        Items.FirstOrDefault(item => string.Equals(item.Model.Id, id, StringComparison.OrdinalIgnoreCase)) is { } item
            ? $"«{item.Name}»"
            : "Подписка"));

    public void ReloadAfterExternalRefresh()
    {
        Reload();
        ProfilesChanged?.Invoke(this, EventArgs.Empty);
    }

    public SubscriptionModel Save(SubscriptionModel? existing, string name, string url, bool enabled, bool useSystemProxy)
    {
        var saved = _controller.Save(existing?.Id, name, url, enabled, useSystemProxy);
        Reload(saved.Id);
        ProfilesChanged?.Invoke(this, EventArgs.Empty);
        return saved;
    }

    public void DeleteSelected()
    {
        if (Selected is null) return;
        Delete(Selected.Model.Id);
    }

    public void Delete(string subscriptionId)
    {
        _controller.Delete(subscriptionId);
        Reload();
        ProfilesChanged?.Invoke(this, EventArgs.Empty);
    }

    public async Task<string> RefreshSelectedAsync()
    {
        if (Selected is null) return string.Empty;
        return await RefreshAsync([Selected.Model.Id]);
    }

    public Task<string> RefreshSavedAsync(string id) => RefreshAsync([id]);
    public Task<string> RefreshAllAsync() => RefreshAsync(Items.Select(x => x.Model.Id));
    public void CancelRefresh() => _refreshCancellation?.Cancel();

    private async Task<string> RefreshAsync(IEnumerable<string> ids)
    {
        if (Busy) return string.Empty;
        var selectedIds = ids.ToArray();
        if (selectedIds.Length == 0) return "Нет подписок для обновления.";

        using var cancellation = new CancellationTokenSource();
        _refreshCancellation = cancellation;
        Busy = true;
        try
        {
            IReadOnlyList<SubscriptionRefreshResult> results;
            try
            {
                results = await _controller.RefreshAllAsync(selectedIds, cancellation.Token);
            }
            catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
            {
                ReloadAfterExternalRefresh();
                return "Обновление остановлено.";
            }

            ReloadAfterExternalRefresh();
            return DescribeResults(results);
        }
        catch (Exception)
        {
            return SubscriptionErrorMessages.SaveFailed;
        }
        finally
        {
            _refreshCancellation = null;
            Busy = false;
        }
    }

    private static string DescribeResults(IReadOnlyList<SubscriptionRefreshResult> results)
    {
        var successful = results.Count(result => result.Success);
        var superseded = results.Count(result => result.Superseded);
        var failures = results.Where(result => !result.Success && !result.Superseded).ToArray();
        var summary = new List<string>();
        if (successful > 0)
            summary.Add($"{(failures.Length == 0 && superseded == 0 ? "Готово. " : string.Empty)}Обновлено подписок: {successful}. " +
                        $"Узлы: добавлено {results.Sum(result => result.Added)}, обновлено {results.Sum(result => result.Updated)}, удалено {results.Sum(result => result.Removed)}.");
        if (failures.Length > 0)
        {
            summary.Add($"Ошибки обновления: {failures.Length}.");
            summary.AddRange(failures.Select(result => result.Error ?? SubscriptionErrorMessages.SaveFailed).Distinct());
        }
        if (superseded > 0)
            summary.Add($"Устаревшие результаты: {superseded}. Подписка изменилась или началось новое обновление.");

        var skipped = results.Sum(result => result.SkippedNonVless);
        var duplicates = results.Sum(result => result.SkippedDuplicates);
        var errors = results.Sum(result => result.ParseErrors.Count);
        if (skipped + duplicates > 0)
            summary.Add($"Пропущено: другие протоколы — {skipped}, повторения — {duplicates}.");
        if (errors > 0)
            summary.Add($"Строк с ошибками: {errors}.");

        return string.Join(Environment.NewLine, summary);
    }

    private void OnPropertyChanged([CallerMemberName] string? name = null) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}
