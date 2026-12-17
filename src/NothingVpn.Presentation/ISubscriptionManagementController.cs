using NothingVpn.Application.Models;

namespace NothingVpn.Presentation;

public interface ISubscriptionManagementController
{
    IReadOnlyList<SubscriptionModel> Load();
    IReadOnlyDictionary<string, IReadOnlyList<string?>> LoadProfileSources();
    SubscriptionModel Save(string? id, string name, string url, bool enabled, bool useSystemProxy = false);
    void Delete(string id);
    Task<SubscriptionRefreshResult> RefreshAsync(string id, CancellationToken cancellationToken = default);
    Task<IReadOnlyList<SubscriptionRefreshResult>> RefreshAllAsync(
        IEnumerable<string> ids,
        CancellationToken cancellationToken = default);
}
