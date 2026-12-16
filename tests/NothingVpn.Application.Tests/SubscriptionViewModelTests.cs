using NothingVpn.Application.Models;
using NothingVpn.Desktop.Wpf;
using NothingVpn.Presentation;

namespace NothingVpn.Application.Tests;

public sealed class SubscriptionViewModelTests
{
    [Fact]
    public void ListItem_ShowsScheduleAndKnownUsageIndependentlyOfExpiry()
    {
        var item = new SubscriptionItemViewModel(new SubscriptionModel
        {
            Enabled = false,
            LastSyncUtc = DateTimeOffset.UtcNow,
            LastError = "Request failed at https://provider.example/private-token",
            UserInfo = new SubscriptionUserInfoModel
            {
                Upload = long.MaxValue,
                Download = long.MaxValue,
                Total = long.MaxValue,
                ExpireUtc = DateTimeOffset.UnixEpoch.AddDays(1),
                ExpirationKnown = true
            }
        }, 12);

        Assert.Equal("Узлы: 12", item.Nodes);
        Assert.Equal("Автообновление выключено", item.NextSync);
        Assert.Equal("Ошибка обновления", item.State);
        Assert.DoesNotContain("private-token", item.Error);
        Assert.StartsWith("Истекла", item.Expires);
        Assert.StartsWith("Использовано:", item.Used);
        Assert.StartsWith("Лимит исчерпан", item.Remaining);
    }

    [Fact]
    public void ListItem_DistinguishesUnknownFromUnlimitedAndShowsNextUpdate()
    {
        var record = new SubscriptionModel { LastSyncUtc = DateTimeOffset.UtcNow };
        var unknown = new SubscriptionItemViewModel(record, 0);
        var unlimited = new SubscriptionItemViewModel(record with
        {
            UserInfo = new SubscriptionUserInfoModel { Total = 0, ExpirationKnown = true }
        }, 0);

        Assert.Equal("Срок неизвестен", unknown.Expires);
        Assert.Equal("Осталось: —", unknown.Remaining);
        Assert.Equal("Без срока", unlimited.Expires);
        Assert.Equal("Без лимита трафика", unlimited.Remaining);
        Assert.StartsWith("Следующее:", unlimited.NextSync);
    }

    [Fact]
    public async Task CancelRefresh_StopsPendingRequestAndReleasesUi()
    {
        var controller = new PendingRefresh();
        var view = new SubscriptionViewModel(controller);
        view.Selected = Assert.Single(view.Items);
        Assert.Equal("Узлы: 2", view.Selected.Nodes);

        var operation = view.RefreshSelectedAsync();
        await controller.Started.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.True(view.Busy);
        view.CancelRefresh();

        Assert.Equal("Обновление остановлено.", await operation);
        Assert.False(view.Busy);
        Assert.True(view.HasSelection);
    }

    private sealed class PendingRefresh : ISubscriptionManagementController
    {
        public TaskCompletionSource Started { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public IReadOnlyList<SubscriptionModel> Load() => [new SubscriptionModel { Id = "feed" }];

        public IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadProfileSources() =>
            new Dictionary<string, IReadOnlyList<string?>> { ["a"] = [null, "feed"], ["b"] = ["feed"] };

        public SubscriptionModel Save(string? id, string name, string url, bool enabled, bool useSystemProxy = false) =>
            throw new NotSupportedException();

        public void Delete(string id) => throw new NotSupportedException();

        public Task<SubscriptionRefreshResult> RefreshAsync(string id, CancellationToken cancellationToken = default) =>
            throw new NotSupportedException();

        public Task<IReadOnlyList<SubscriptionRefreshResult>> RefreshAllAsync(IEnumerable<string> ids,
            CancellationToken cancellationToken = default)
        {
            Started.SetResult();
            return new TaskCompletionSource<IReadOnlyList<SubscriptionRefreshResult>>().Task.WaitAsync(cancellationToken);
        }
    }
}
