using NothingVpn.Application.Models;
using NothingVpn.Infrastructure.Security;
using NothingVpn.Domain.Subscriptions;

namespace NothingVpn.Infrastructure.Store;

internal sealed class JsonProfileStore
{
    private static readonly StringComparer IdComparer = StringComparer.OrdinalIgnoreCase;
    private readonly string _path;

    public JsonProfileStore(string path) => _path = Path.GetFullPath(path);

    public IReadOnlyList<VpnProfile> Load() => VisibleProfiles(LoadAll());

    public IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadSources() => LoadAll()
        .GroupBy(profile => profile.Id, IdComparer)
        .ToDictionary(group => group.Key, group => (IReadOnlyList<string?>)group.Select(profile => profile.SubscriptionId)
            .Distinct(IdComparer).Order(IdComparer).ToArray(), IdComparer);

    public IReadOnlyList<VpnProfile> Upsert(VpnProfile profile, bool preserveEngine)
    {
        lock (DpapiJsonFile.GetFileLock(_path))
        {
            var list = DpapiJsonFile.LoadForUpdate<List<VpnProfile>>(_path);
            var index = list.FindIndex(p => IdComparer.Equals(p.Id, profile.Id) &&
                                            IdComparer.Equals(p.SubscriptionId, profile.SubscriptionId));
            if (index >= 0)
            {
                if (preserveEngine)
                    profile.Engine = list[index].Engine;
                list[index] = profile;
            }
            else
            {
                list.Add(profile);
            }

            Save(list);
            return VisibleProfiles(list);
        }
    }

    public IReadOnlyList<VpnProfile> Delete(string profileId, string? subscriptionId = null)
    {
        lock (DpapiJsonFile.GetFileLock(_path))
        {
            var list = DpapiJsonFile.LoadForUpdate<List<VpnProfile>>(_path);
            // За время подтверждения удаления видимая версия могла смениться.
            if (list.RemoveAll(p => IdComparer.Equals(p.Id, profileId) &&
                                    IdComparer.Equals(p.SubscriptionId, subscriptionId)) > 0)
                Save(list);

            return VisibleProfiles(list);
        }
    }

    public ProfileSyncResult SyncForSubscription(
        string subscriptionId,
        IReadOnlyList<VpnProfile> profilesFromSubscription,
        Action<ProfileSyncResult>? commit,
        bool removalConfirmed)
    {
        lock (DpapiJsonFile.GetFileLock(_path))
        {
            var current = DpapiJsonFile.LoadForUpdate<List<VpnProfile>>(_path);
            var incoming = profilesFromSubscription.DistinctBy(p => p.Id, IdComparer).ToDictionary(p => p.Id, IdComparer);
            var existingIds = current.Where(p => IdComparer.Equals(p.SubscriptionId, subscriptionId))
                .Select(p => p.Id).ToHashSet(IdComparer);
            if (!removalConfirmed && SubscriptionSyncPolicy.RequiresConfirmation(
                    existingIds.Count, existingIds.Count(id => !incoming.ContainsKey(id))))
                return new ProfileSyncResult { RequiresConfirmation = true };

            var list = new List<VpnProfile>(current.Count + incoming.Count);
            var updated = 0;
            var removed = 0;
            foreach (var profile in current)
            {
                if (!IdComparer.Equals(profile.SubscriptionId, subscriptionId))
                {
                    list.Add(profile);
                }
                else if (incoming.Remove(profile.Id, out var replacement))
                {
                    replacement.SubscriptionId = subscriptionId;
                    replacement.Engine = profile.Engine;
                    list.Add(replacement);
                    updated++;
                }
                else
                {
                    removed++;
                }
            }

            foreach (var profile in incoming.Values)
            {
                profile.SubscriptionId = subscriptionId;
                list.Add(profile);
            }

            var result = new ProfileSyncResult
            {
                Profiles = VisibleProfiles(list),
                Added = incoming.Count,
                Updated = updated,
                Removed = removed
            };
            DpapiJsonFile.SaveWithRollback(_path, list, current, () => commit?.Invoke(result));
            return result;
        }
    }

    public IReadOnlyList<VpnProfile> DeleteBySubscription(string subscriptionId, Action<IReadOnlyList<VpnProfile>>? commit)
    {
        lock (DpapiJsonFile.GetFileLock(_path))
        {
            var current = DpapiJsonFile.LoadForUpdate<List<VpnProfile>>(_path);
            var list = current.Where(p => !IdComparer.Equals(p.SubscriptionId, subscriptionId)).ToList();
            var visible = VisibleProfiles(list);
            if (list.Count == current.Count)
                commit?.Invoke(visible);
            else
                DpapiJsonFile.SaveWithRollback(_path, list, current, () => commit?.Invoke(visible));
            return visible;
        }
    }

    private List<VpnProfile> LoadAll() => DpapiJsonFile.LoadOrDefault(_path, static () => new List<VpnProfile>());

    private static IReadOnlyList<VpnProfile> VisibleProfiles(List<VpnProfile> profiles) => profiles
        .GroupBy(p => p.Id, IdComparer)
        .Select(group => group.FirstOrDefault(p => p.SubscriptionId is null) ??
                         group.MinBy(p => p.SubscriptionId, IdComparer)!)
        .ToList();

    private void Save(List<VpnProfile> profiles) => DpapiJsonFile.Save(_path, profiles);
}
