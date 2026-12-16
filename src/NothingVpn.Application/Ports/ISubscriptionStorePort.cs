using NothingVpn.Application.Models;

namespace NothingVpn.Application.Ports;

public interface ISubscriptionStorePort
{
    IReadOnlyList<SubscriptionModel> Load();
    IReadOnlyList<SubscriptionModel> LoadForUpdate();
    SubscriptionModel Upsert(SubscriptionModel subscription, Action? commit = null);
    IReadOnlyList<SubscriptionModel> Delete(string subscriptionId, Action? commit = null);
}
