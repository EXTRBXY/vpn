using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Infrastructure.Store;

namespace NothingVpn.Infrastructure.Ports;

public sealed class ProfileStorePort : IProfileStorePort
{
    private readonly JsonProfileStore _store;

    public ProfileStorePort(IAppPathsPort appPathsPort)
    {
        _store = new JsonProfileStore(appPathsPort.Get().ProfilesJsonPath);
    }

    public IReadOnlyList<VpnProfile> Load() => _store.Load();

    public IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadSources() => _store.LoadSources();

    public IReadOnlyList<VpnProfile> Upsert(VpnProfile profile, bool preserveEngine = false)
        => _store.Upsert(profile, preserveEngine);

    public IReadOnlyList<VpnProfile> Delete(string profileId, string? subscriptionId = null)
        => _store.Delete(profileId, subscriptionId);

    public ProfileSyncResult SyncForSubscription(string subscriptionId, IReadOnlyList<VpnProfile> profilesFromSubscription,
        Action<ProfileSyncResult>? commit = null, bool removalConfirmed = false) =>
        _store.SyncForSubscription(subscriptionId, profilesFromSubscription, commit, removalConfirmed);

    public IReadOnlyList<VpnProfile> DeleteBySubscription(string subscriptionId, Action<IReadOnlyList<VpnProfile>>? commit = null)
        => _store.DeleteBySubscription(subscriptionId, commit);
}

