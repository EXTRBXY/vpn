using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Infrastructure.Ports;
using NothingVpn.Presentation;

namespace NothingVpn.Application.Tests;

/// <summary>Выбранный пользователем движок профиля переживает импорт, правку и синхронизацию подписки.</summary>
public sealed class ProfileEngineSelectionTests : IDisposable
{
    private const string RealityLink =
        "vless://11111111-2222-3333-4444-555555555555@node.example.com:443?type=tcp&security=reality" +
        "&sni=www.example.org&pbk=key&sid=a1&flow=xtls-rprx-vision#node";

    private const string XhttpLink =
        "vless://11111111-2222-3333-4444-555555555555@node.example.com:443?type=xhttp&security=tls&path=%2Fxh#xh";

    private readonly string _root = Path.Combine(Path.GetTempPath(), "NothingVpn.Tests", Guid.NewGuid().ToString("N"));
    private readonly ProfileStorePort _store;
    private readonly ProfileService _service;

    public ProfileEngineSelectionTests()
    {
        Directory.CreateDirectory(_root);
        _store = new ProfileStorePort(new FakeAppPathsPort(_root));
        _service = new ProfileService(_store, new ProfileParserPort());
    }

    [Fact]
    public void Upsert_StoresChosenEngine()
    {
        var saved = _service.UpsertFromVlessLink(RealityLink, null, OutboundEngine.SingBox);

        Assert.Equal(OutboundEngine.SingBox, saved.Engine);
        Assert.Equal(OutboundEngine.SingBox, _store.Load().Single().Engine);
    }

    [Fact]
    public void Upsert_RejectsSingBoxForXhttp()
    {
        Assert.Throws<ArgumentException>(() => _service.UpsertFromVlessLink(XhttpLink, null, OutboundEngine.SingBox));
        Assert.Empty(_store.Load());
    }

    [Fact]
    public void Import_KeepsEngineOfExistingProfile()
    {
        _service.UpsertFromVlessLink(RealityLink, null, OutboundEngine.SingBox);

        _service.ImportFromVlessLink(RealityLink);

        Assert.Equal(OutboundEngine.SingBox, _store.Load().Single().Engine);
    }

    [Fact]
    public void SubscriptionSync_KeepsEngineOfExistingProfile()
    {
        var fromSubscription = new ProfileParserPort().ParseVlessLink(RealityLink);
        fromSubscription.SubscriptionId = "sub";
        _store.SyncForSubscription("sub", [fromSubscription]);
        var stored = _store.Load().Single();
        stored.Engine = OutboundEngine.SingBox;
        _store.Upsert(stored);

        var refreshed = new ProfileParserPort().ParseVlessLink(RealityLink);
        refreshed.SubscriptionId = "sub";
        _store.SyncForSubscription("sub", [refreshed]);

        Assert.Equal(OutboundEngine.SingBox, _store.Load().Single().Engine);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void ManualImport_AndSubscription_PreserveSeparateVersions(bool importFirst)
    {
        var online = ParseReality("Подписка");
        online.Engine = OutboundEngine.Xray;
        if (importFirst)
            _service.ImportFromVlessLink(RealityLink);
        _store.SyncForSubscription("feed", [online]);
        if (!importFirst)
            _service.ImportFromVlessLink(RealityLink);

        var reopened = new ProfileStorePort(new FakeAppPathsPort(_root));
        var visible = Assert.Single(reopened.Load());
        Assert.Null(visible.SubscriptionId);
        Assert.Equal("node", visible.Name);
        Assert.Equal(OutboundEngine.Auto, visible.Engine);

        var management = new ProfileManagementController(new ProfileService(reopened, new ProfileParserPort()), visible.Id);
        var afterDelete = management.Delete(visible.Id);
        Assert.Equal(visible.Id, afterDelete.ActiveProfileId);
        Assert.Null(afterDelete.ChangedActiveProfileId);
        var remaining = Assert.Single(reopened.Load());
        Assert.Equal("Подписка", remaining.Name);
        Assert.Equal(OutboundEngine.Xray, remaining.Engine);
        Assert.Equal("feed", remaining.SubscriptionId);
    }

    [Theory]
    [InlineData("A")]
    [InlineData("B")]
    public void OverlappingSubscriptions_KeepSourceDataAcrossRefreshAndRemoval(string removedSource)
    {
        var fromB = ParseReality("B");
        fromB.Fingerprint = "firefox";
        fromB.Engine = OutboundEngine.Xray;
        var fromA = ParseReality("A");
        fromA.Engine = OutboundEngine.SingBox;
        _store.SyncForSubscription("B", [fromB]);
        _store.SyncForSubscription("a", [fromA]);
        var refreshedA = ParseReality("A (новый)");
        refreshedA.Fingerprint = "chrome";
        var result = _store.SyncForSubscription("a", [refreshedA]);
        Assert.Equal(1, result.Updated);
        Assert.Equal("a", Assert.Single(result.Profiles).SubscriptionId);

        var reopened = new ProfileStorePort(new FakeAppPathsPort(_root));
        reopened.DeleteBySubscription(removedSource);
        var remaining = Assert.Single(reopened.Load());
        Assert.Equal(fromA.Id, remaining.Id);
        Assert.Equal(removedSource == "A" ? "B" : "A (новый)", remaining.Name);
        Assert.Equal(removedSource == "A" ? "firefox" : "chrome", remaining.Fingerprint);
        Assert.Equal(removedSource == "A" ? OutboundEngine.Xray : OutboundEngine.SingBox, remaining.Engine);

        var replacement = new ProfileParserPort().ParseVlessLink(XhttpLink);
        var rotation = reopened.SyncForSubscription(remaining.SubscriptionId!, [replacement]);
        Assert.Equal(1, rotation.Removed);
        Assert.Equal(replacement.Id, Assert.Single(reopened.Load()).Id);
    }

    [Fact]
    public void ConfirmedDelete_AfterSourceChanged_DoesNotRemoveAnotherSource()
    {
        _store.SyncForSubscription("A", [ParseReality("Первый")]);
        _store.SyncForSubscription("B", [ParseReality("Второй")]);
        var confirmed = Assert.Single(_store.Load());
        var controller = new ProfileManagementController(_service, confirmed.Id);
        _store.DeleteBySubscription(confirmed.SubscriptionId!);

        var remaining = controller.Delete(confirmed.Id, confirmed.SubscriptionId);
        Assert.Equal("B", Assert.Single(remaining.Profiles).SubscriptionId);
        Assert.Equal(confirmed.Id, remaining.ActiveProfileId);
        var afterDelete = controller.Delete(confirmed.Id, "B");
        Assert.Empty(afterDelete.Profiles);
    }

    [Fact]
    public void EditManualProfile_WithNewId_RevealsPreviousSubscriptionVersion()
    {
        var subscribed = ParseReality("Исходный");
        _store.SyncForSubscription("feed", [subscribed]);
        _service.UpsertFromVlessLink(RealityLink, "Ручной", OutboundEngine.SingBox);
        var controller = new ProfileManagementController(_service, subscribed.Id);

        var edited = controller.Edit(subscribed.Id, XhttpLink, "Новый", OutboundEngine.Xray);

        var reopened = new ProfileStorePort(new FakeAppPathsPort(_root));
        Assert.Equal("Исходный", Assert.Single(reopened.Load(), p => p.Id == subscribed.Id).Name);
        Assert.Null(Assert.Single(reopened.Load(), p => p.Id == edited.Id).SubscriptionId);
        Assert.Equal(edited.Id, controller.Load().ActiveProfileId);
    }

    private static VpnProfile ParseReality(string name)
    {
        var parsed = new ProfileParserPort().ParseVlessLink(RealityLink);
        parsed.Name = name;
        return parsed;
    }

    public void Dispose()
    {
        if (Directory.Exists(_root))
            Directory.Delete(_root, recursive: true);
    }

    private sealed class FakeAppPathsPort(string root) : IAppPathsPort
    {
        public AppPathsModel Get() => new()
        {
            BaseDir = root,
            ConfigsDir = Path.Combine(root, "configs"),
            RuleSetsDir = Path.Combine(root, "rulesets"),
            LogsDir = Path.Combine(root, "logs"),
            ProfilesJsonPath = Path.Combine(root, "profiles.json"),
            SubscriptionsJsonPath = Path.Combine(root, "subscriptions.json"),
            StateJsonPath = Path.Combine(root, "state.json")
        };
    }
}
