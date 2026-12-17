using NothingVpn.Application.Models;

namespace NothingVpn.Application.Ports;

public interface ISubscriptionFetcherPort
{
    Task<SubscriptionFetchResult> FetchAsync(string url, bool useSystemProxy = false, CancellationToken cancellationToken = default);
}
