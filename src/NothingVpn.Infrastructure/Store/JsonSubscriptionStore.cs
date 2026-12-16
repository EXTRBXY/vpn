using System.Text.Json;
using System.Text.Json.Serialization;
using NothingVpn.Domain.Subscriptions;
using NothingVpn.Infrastructure.Security;

namespace NothingVpn.Infrastructure.Store;

internal sealed class SubscriptionRecord
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string Url { get; set; } = string.Empty;
    public bool Enabled { get; set; } = true;
    public bool UseSystemProxy { get; set; }
    public DateTimeOffset? LastSyncUtc { get; set; }
    public string? LastError { get; set; }
    public int UpdateIntervalHours { get; set; } = SubscriptionSyncPolicy.DefaultUpdateIntervalHours;
    // Версии до 0.8.5 включительно читают числа как long и не принимают JSON null.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? Upload { get; set; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? Download { get; set; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? Total { get; set; }
    public DateTimeOffset? ExpireUtc { get; set; }
    public bool? ExpirationKnown { get; set; }
}

internal sealed class JsonSubscriptionStore
{
    private readonly string _path;

    public JsonSubscriptionStore(string path) => _path = Path.GetFullPath(path);

    public IReadOnlyList<SubscriptionRecord> Load()
        => DpapiJsonFile.LoadOrDefault(_path, defaultFactory: () => new List<SubscriptionRecord>());

    public IReadOnlyList<SubscriptionRecord> LoadForUpdate() => DpapiJsonFile.LoadForUpdate<List<SubscriptionRecord>>(_path);

    public SubscriptionRecord Upsert(SubscriptionRecord subscription, Action? commit)
    {
        lock (DpapiJsonFile.GetFileLock(_path))
        {
            var original = LoadForUpdate();
            var list = original.ToList();
            var idx = list.FindIndex(s => string.Equals(s.Id, subscription.Id, StringComparison.OrdinalIgnoreCase));
            if (idx >= 0)
                list[idx] = subscription;
            else
                list.Add(subscription);

            DpapiJsonFile.SaveWithRollback(_path, list, original, commit);
            return subscription;
        }
    }

    public IReadOnlyList<SubscriptionRecord> Delete(string subscriptionId, Action? commit)
    {
        lock (DpapiJsonFile.GetFileLock(_path))
        {
            var original = LoadForUpdate();
            var list = original.Where(s => !string.Equals(s.Id, subscriptionId, StringComparison.OrdinalIgnoreCase)).ToList();
            DpapiJsonFile.SaveWithRollback(_path, list, original, commit);
            return list;
        }
    }
}
