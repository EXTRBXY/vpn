using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Infrastructure.Diagnostics;
using NothingVpn.Infrastructure.Ports;
using NothingVpn.Presentation;

namespace NothingVpn.Application.Tests;

[Collection("StorageIssueRegistry")]
public sealed class SubscriptionStorageTransactionTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), "NothingVpn.Tests", Guid.NewGuid().ToString("N"));
    private readonly ProfileParserPort _parser = new();

    [Theory]
    [InlineData(true, false, FileShare.Read)]
    [InlineData(false, false, FileShare.Read)]
    [InlineData(true, true, FileShare.Read)]
    [InlineData(false, true, FileShare.Read)]
    [InlineData(true, false, FileShare.None)]
    [InlineData(true, true, FileShare.None)]
    [InlineData(false, false, FileShare.None)]
    [InlineData(false, true, FileShare.None)]
    public async Task FailedWrite_RestoresHiddenProfilesMetadataAndChoice_ThenAllowsRetry(
        bool lockState, bool delete, FileShare share)
    {
        var paths = new TestPaths(_root);
        var feed = new Feed { Body = Link("shared", "Источник") + "\n" + Link("old", "Выбранный") };
        var store = new ProfileStorePort(paths);
        var settings = OpenSettings(paths);
        var service = new SubscriptionService(new SubscriptionStorePort(paths), feed, store, _parser,
            settings, new LogPort(new InMemoryLogStore()));
        var sub = service.AddOrUpdate(null, "Моя", "https://provider.example/test");
        var manual = _parser.ParseVlessLink(Link("shared", "Ручной"));
        manual.Engine = OutboundEngine.Xray;
        store.Upsert(manual);
        Assert.True((await service.RefreshAsync(sub.Id)).Success);
        var firstSync = service.GetSubscription(sub.Id)!.LastSyncUtc;
        Assert.NotNull(firstSync);
        var active = store.Load().Single(p => p.SubscriptionId == sub.Id).Id;
        settings.UpdateState(s =>
        {
            s.ActiveProfileId = active;
            s.CloseBehavior = AppCloseBehavior.Exit;
        });

        feed.Body = Link("new", "Замена");
        var lockedFile = lockState ? paths.Get().StateJsonPath : paths.Get().SubscriptionsJsonPath;
        using (File.Open(lockedFile, FileMode.Open, FileAccess.Read, share))
        {
            if (delete)
                Assert.Throws<InvalidOperationException>(() => service.Delete(sub.Id));
            else
            {
                var failed = await service.RefreshAsync(sub.Id);
                Assert.False(failed.Success);
                Assert.Contains(SubscriptionErrorMessages.SaveFailed, failed.Error);
                if (!lockState && share == FileShare.Read)
                    Assert.Contains(SubscriptionErrorMessages.ErrorNotSaved, failed.Error);
            }
        }

        var reopened = new ProfileStorePort(paths);
        var saved = Assert.Single(new SubscriptionStorePort(paths).Load());
        Assert.Equal(firstSync, saved.LastSyncUtc);
        Assert.Equal(sub.Id, saved.Id);
        Assert.Equal(2, reopened.Load().Count);
        Assert.Contains(sub.Id, reopened.LoadSources()[manual.Id]);
        var visible = reopened.Load().Single(p => p.Id == manual.Id);
        Assert.Null(visible.SubscriptionId);
        Assert.Equal("Ручной", visible.Name);
        Assert.Equal(OutboundEngine.Xray, visible.Engine);
        Assert.Contains(reopened.Load(), p => p.Id == active);
        var state = OpenSettings(paths).GetState();
        Assert.Equal(active, state.ActiveProfileId);
        Assert.False(state.ProfileSelectionRequired);
        Assert.Equal(AppCloseBehavior.Exit, state.CloseBehavior);

        if (delete)
        {
            service.Delete(sub.Id);
            Assert.Empty(new SubscriptionStorePort(paths).Load());
        }
        else
        {
            Assert.True((await service.RefreshAsync(sub.Id)).Success);
            Assert.Contains(reopened.Load(), p => p.Name == "Замена");
        }

        Assert.DoesNotContain(reopened.Load(), p => p.Id == active);
        Assert.Null(Assert.Single(reopened.LoadSources()[manual.Id]));
        var screen = new ConnectionScreenController(new ProfileService(reopened, _parser), OpenSettings(paths));
        Assert.Null(screen.Load().SelectedProfile);
        Assert.True(OpenSettings(paths).GetState().ProfileSelectionRequired);
        Assert.Empty(Directory.GetFiles(_root, "*.tmp"));
    }

    private static SettingsService OpenSettings(TestPaths paths) =>
        new(new AppStateStore(new StateStorePort(paths)), new PathPolicyPort());

    private static string Link(string host, string name) =>
        $"vless://11111111-2222-3333-4444-555555555555@{host}.example:443?security=tls#{name}";

    public void Dispose()
    {
        if (Directory.Exists(_root))
            Directory.Delete(_root, true);
    }

    private sealed class TestPaths(string root) : IAppPathsPort
    {
        public AppPathsModel Get() => new()
        {
            ProfilesJsonPath = Path.Combine(root, "profiles.json"),
            SubscriptionsJsonPath = Path.Combine(root, "subscriptions.json"),
            StateJsonPath = Path.Combine(root, "state.json")
        };
    }

    private sealed class Feed : ISubscriptionFetcherPort
    {
        public string Body { get; set; } = "";

        public Task<SubscriptionFetchResult> FetchAsync(string url, bool useSystemProxy = false,
            CancellationToken cancellationToken = default) =>
            Task.FromResult(new SubscriptionFetchResult { Success = true, StatusCode = 200, Body = Body });
    }
}
