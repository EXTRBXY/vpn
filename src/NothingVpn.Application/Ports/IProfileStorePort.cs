using NothingVpn.Application.Models;

namespace NothingVpn.Application.Ports;

public interface IProfileStorePort
{
    IReadOnlyList<VpnProfile> Load();
    IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadSources();
    IReadOnlyList<VpnProfile> Upsert(VpnProfile profile, bool preserveEngine = false);
    IReadOnlyList<VpnProfile> Delete(string profileId, string? subscriptionId = null);
    ProfileSyncResult SyncForSubscription(string subscriptionId, IReadOnlyList<VpnProfile> profilesFromSubscription,
        Action<ProfileSyncResult>? commit = null, bool removalConfirmed = false);
    IReadOnlyList<VpnProfile> DeleteBySubscription(string subscriptionId, Action<IReadOnlyList<VpnProfile>>? commit = null);
}

