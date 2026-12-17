using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Infrastructure.Store;

namespace NothingVpn.Infrastructure.Ports;

public sealed class SubscriptionStorePort : ISubscriptionStorePort
{
    private readonly JsonSubscriptionStore _store;

    public SubscriptionStorePort(IAppPathsPort appPathsPort)
        => _store = new JsonSubscriptionStore(appPathsPort.Get().SubscriptionsJsonPath);

    public IReadOnlyList<SubscriptionModel> Load()
        => _store.Load().Select(ToModel).ToList();

    public IReadOnlyList<SubscriptionModel> LoadForUpdate()
        => _store.LoadForUpdate().Select(ToModel).ToList();

    public SubscriptionModel Upsert(SubscriptionModel subscription, Action? commit = null)
        => ToModel(_store.Upsert(ToRecord(subscription), commit));

    public IReadOnlyList<SubscriptionModel> Delete(string subscriptionId, Action? commit = null)
        => _store.Delete(subscriptionId, commit).Select(ToModel).ToList();

    private static SubscriptionModel ToModel(SubscriptionRecord source) => new()
    {
        Id = source.Id,
        Name = source.Name,
        Url = source.Url,
        Enabled = source.Enabled,
        UseSystemProxy = source.UseSystemProxy,
        LastSyncUtc = source.LastSyncUtc,
        LastError = source.LastError,
        UpdateIntervalHours = source.UpdateIntervalHours,
        UserInfo = ToUserInfo(source)
    };

    private static SubscriptionUserInfoModel ToUserInfo(SubscriptionRecord source)
    {
        return new SubscriptionUserInfoModel
        {
            Upload = ReadCounter(source.Upload, source.ExpirationKnown.HasValue),
            Download = ReadCounter(source.Download, source.ExpirationKnown.HasValue),
            Total = ReadCounter(source.Total, source.ExpirationKnown.HasValue),
            ExpireUtc = source.ExpireUtc,
            ExpirationKnown = source.ExpirationKnown ?? source.ExpireUtc.HasValue
        };
    }

    // В старой схеме ноль мог означать как отсутствие поля в заголовке, так и явное значение.
    private static long? ReadCounter(long? value, bool hasNullableCounters) =>
        value is > 0 || (hasNullableCounters && value == 0) ? value : null;

    private static SubscriptionRecord ToRecord(SubscriptionModel source) => new()
    {
        Id = source.Id,
        Name = source.Name,
        Url = source.Url,
        Enabled = source.Enabled,
        UseSystemProxy = source.UseSystemProxy,
        LastSyncUtc = source.LastSyncUtc,
        LastError = source.LastError,
        UpdateIntervalHours = source.UpdateIntervalHours,
        Upload = source.UserInfo.Upload,
        Download = source.UserInfo.Download,
        Total = source.UserInfo.Total,
        ExpireUtc = source.UserInfo.ExpireUtc,
        ExpirationKnown = source.UserInfo.ExpirationKnown
    };
}
