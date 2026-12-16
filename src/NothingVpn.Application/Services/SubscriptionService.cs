using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Domain.Models;
using NothingVpn.Domain.Subscriptions;

namespace NothingVpn.Application.Services;

public sealed class SubscriptionService(
    ISubscriptionStorePort subscriptionStore,
    ISubscriptionFetcherPort fetcher,
    IProfileStorePort profileStore,
    IProfileParserPort profileParser,
    ISettingsService settingsService,
    ILogPort log) : ISubscriptionService
{
    private static readonly StringComparer IdComparer = StringComparer.OrdinalIgnoreCase;
    private readonly object _gate = new();
    private readonly Dictionary<string, RefreshRequest> _requests = new(IdComparer);

    public IReadOnlyList<SubscriptionModel> GetSubscriptions()
    {
        lock (_gate)
            return subscriptionStore.Load();
    }

    public IReadOnlyDictionary<string, IReadOnlyList<string?>> GetProfileSources() => profileStore.LoadSources();

    public SubscriptionModel? GetSubscription(string subscriptionId)
    {
        lock (_gate)
            return FindSubscription(subscriptionId);
    }

    public SubscriptionModel AddOrUpdate(string? subscriptionId, string name, string url, bool enabled = true, bool useSystemProxy = false)
    {
        SubscriptionUrlValidator.EnsureValid(url);
        var trimmedName = SanitizeName(name);
        if (trimmedName.Length == 0)
            throw new ArgumentException("Название подписки обязательно.", nameof(name));

        var id = string.IsNullOrWhiteSpace(subscriptionId) ? Guid.NewGuid().ToString("N") : subscriptionId.Trim();
        var address = url.Trim();
        lock (_gate)
        {
            var subscriptions = ReadSubscriptionsForUpdate();
            var existing = subscriptions.FirstOrDefault(s => IdComparer.Equals(s.Id, id));
            var changedAddress = existing is null || !SubscriptionUrlValidator.SameAddress(existing.Url, address);
            if (changedAddress && subscriptions.Any(s => !IdComparer.Equals(s.Id, id) && SubscriptionUrlValidator.SameAddress(s.Url, address)))
                throw new InvalidOperationException("Подписка с таким адресом уже существует.");

            var updated = new SubscriptionModel
            {
                Id = existing?.Id ?? id,
                Name = trimmedName,
                Url = address,
                Enabled = enabled,
                UseSystemProxy = useSystemProxy,
                LastSyncUtc = changedAddress ? null : existing!.LastSyncUtc,
                LastError = changedAddress ? null : existing!.LastError,
                UpdateIntervalHours = changedAddress ? SubscriptionSyncPolicy.DefaultUpdateIntervalHours : existing!.UpdateIntervalHours,
                UserInfo = changedAddress ? new SubscriptionUserInfoModel() : existing!.UserInfo
            };
            SubscriptionModel saved;
            try
            {
                saved = subscriptionStore.Upsert(updated);
            }
            catch (Exception ex)
            {
                throw new InvalidOperationException(StorageError(ex), ex);
            }
            _requests.Remove(id);
            return saved;
        }
    }

    public void Delete(string subscriptionId)
    {
        if (string.IsNullOrWhiteSpace(subscriptionId))
            throw new ArgumentException("Не выбрана подписка.", nameof(subscriptionId));

        lock (_gate)
        {
            if (!ReadSubscriptionsForUpdate().Any(s => IdComparer.Equals(s.Id, subscriptionId)))
                return;

            try
            {
                profileStore.DeleteBySubscription(subscriptionId, profiles =>
                    subscriptionStore.Delete(subscriptionId, () => ClearActiveProfileIfMissing(profiles)));
                _requests.Remove(subscriptionId);
            }
            catch (Exception ex)
            {
                throw new InvalidOperationException(StorageError(ex), ex);
            }
        }
    }

    public async Task<SubscriptionRefreshResult> RefreshAsync(string subscriptionId, CancellationToken cancellationToken = default)
    {
        try
        {
            return await RefreshCoreAsync(subscriptionId, dueOnly: false, cancellationToken).ConfigureAwait(false)
                ?? new SubscriptionRefreshResult { SubscriptionId = subscriptionId, Error = SubscriptionErrorMessages.NotFound };
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            return new SubscriptionRefreshResult { SubscriptionId = subscriptionId, Error = StorageError(ex) };
        }
    }

    public async Task<IReadOnlyList<SubscriptionRefreshResult>> RefreshAllDueAsync(CancellationToken cancellationToken = default)
    {
        cancellationToken.ThrowIfCancellationRequested();
        var ids = GetSubscriptions().Select(subscription => subscription.Id).ToArray();
        var results = new List<SubscriptionRefreshResult>();
        foreach (var id in ids)
        {
            cancellationToken.ThrowIfCancellationRequested();
            try
            {
                var result = await RefreshCoreAsync(id, dueOnly: true, cancellationToken).ConfigureAwait(false);
                if (result is not null && !result.Superseded)
                    results.Add(result);
            }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                results.Add(new SubscriptionRefreshResult { SubscriptionId = id, Error = StorageError(ex) });
            }
        }

        cancellationToken.ThrowIfCancellationRequested();
        if (results.Count > 0)
        {
            var failed = results.Count(r => !r.Success);
            Log(LogLevel.Info, $"Автообновление подписок: успешно {results.Count - failed}, с ошибкой {failed}.");
        }
        return results;
    }

    public bool IsDue(SubscriptionModel subscription, DateTimeOffset utcNow) =>
        subscription.Enabled &&
        (SubscriptionSyncPolicy.NextUpdate(subscription.LastSyncUtc, subscription.UpdateIntervalHours) ?? DateTimeOffset.MinValue) <= utcNow;

    private async Task<SubscriptionRefreshResult?> RefreshCoreAsync(string subscriptionId, bool dueOnly, CancellationToken cancellationToken)
    {
        RefreshRequest request;
        lock (_gate)
        {
            cancellationToken.ThrowIfCancellationRequested();
            var subscription = ReadSubscriptionsForUpdate().FirstOrDefault(s => IdComparer.Equals(s.Id, subscriptionId));
            if (subscription is null || (dueOnly && !IsDue(subscription, DateTimeOffset.UtcNow)))
                return null;

            request = new RefreshRequest(subscription);
            _requests[subscriptionId] = request;
        }

        try
        {
            var payload = await DownloadAsync(request.Subscription, cancellationToken).ConfigureAwait(false);
            lock (_gate)
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (!IsCurrent(subscriptionId, request))
                    return Superseded(subscriptionId);

                var result = Apply(request.Subscription, payload, removalConfirmed: false);
                if (result is not null)
                    return result;
            }

            // При резком сокращении только отдельная полная загрузка может подтвердить удаление.
            var confirmation = await DownloadAsync(request.Subscription, cancellationToken).ConfigureAwait(false);
            lock (_gate)
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (!IsCurrent(subscriptionId, request))
                    return Superseded(subscriptionId);

                if (confirmation.Error is not null || !payload.Profiles.Select(p => p.Id).ToHashSet(IdComparer)
                        .SetEquals(confirmation.Profiles.Select(p => p.Id)))
                    return Reject(request.Subscription, confirmation, SubscriptionErrorMessages.NotConfirmed);

                return Apply(request.Subscription, confirmation, removalConfirmed: true);
            }
        }
        finally
        {
            lock (_gate)
            {
                if (IsCurrent(subscriptionId, request))
                    _requests.Remove(subscriptionId);
            }
        }
    }

    private SubscriptionModel? FindSubscription(string id) =>
        subscriptionStore.Load().FirstOrDefault(s => IdComparer.Equals(s.Id, id));

    private IReadOnlyList<SubscriptionModel> ReadSubscriptionsForUpdate()
    {
        try
        {
            return subscriptionStore.LoadForUpdate();
        }
        catch (Exception ex)
        {
            throw new InvalidOperationException(StorageError(ex), ex);
        }
    }

    private bool IsCurrent(string id, RefreshRequest request) =>
        ReferenceEquals(_requests.GetValueOrDefault(id), request);

    private SubscriptionRefreshResult? Apply(SubscriptionModel current, DownloadedSubscription payload, bool removalConfirmed)
    {
        if (payload.Error is { } error)
            return Reject(current, payload, error);

        try
        {
            var activeCleared = false;
            var updated = WithHeaders(current, payload.Headers!) with { LastSyncUtc = DateTimeOffset.UtcNow, LastError = null };
            var sync = profileStore.SyncForSubscription(current.Id, payload.Profiles, change =>
                subscriptionStore.Upsert(updated, () => activeCleared = ClearActiveProfileIfMissing(change.Profiles)),
                removalConfirmed);
            if (sync.RequiresConfirmation)
                return null;

            Log(LogLevel.Info, $"Подписка обновлена. Добавлено {sync.Added}, обновлено {sync.Updated}, удалено {sync.Removed}.");
            if (activeCleared)
                Log(LogLevel.Info, "Выбранный профиль удалён из подписки. Выберите другой профиль.");

            return new SubscriptionRefreshResult
            {
                SubscriptionId = current.Id,
                Success = true,
                Added = sync.Added,
                Updated = sync.Updated,
                Removed = sync.Removed,
                SkippedNonVless = payload.SkippedOther,
                SkippedDuplicates = payload.SkippedDuplicates,
                ActiveProfileCleared = activeCleared
            };
        }
        catch (Exception ex)
        {
            return Reject(current, payload, StorageError(ex));
        }
    }

    private async Task<DownloadedSubscription> DownloadAsync(SubscriptionModel subscription, CancellationToken cancellationToken)
    {
        SubscriptionFetchResult fetch;
        try
        {
            // Старая запись могла попасть на диск до проверки адреса в редакторе.
            SubscriptionUrlValidator.EnsureValid(subscription.Url);
            fetch = await fetcher.FetchAsync(subscription.Url, subscription.UseSystemProxy, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is not OperationCanceledException || !cancellationToken.IsCancellationRequested)
        {
            fetch = new SubscriptionFetchResult();
        }

        cancellationToken.ThrowIfCancellationRequested();
        if (fetch.StatusCode == 206 || fetch.Headers.Keys.Contains("Content-Range", IdComparer))
            return new DownloadedSubscription { Error = SubscriptionErrorMessages.Incomplete };
        if (!fetch.Success || fetch.StatusCode != 200)
            return new DownloadedSubscription { Error = fetch.Error ?? SubscriptionErrorMessages.HttpStatus(fetch.StatusCode) };

        string decoded;
        try
        {
            decoded = SubscriptionBodyDecoder.DecodeBody(fetch.Body);
        }
        catch (InvalidOperationException)
        {
            return new DownloadedSubscription { Error = SubscriptionErrorMessages.InvalidBody };
        }

        var extraction = SubscriptionLinkExtractor.Extract(decoded);
        var profiles = new Dictionary<string, VpnProfile>(IdComparer);
        var skippedDuplicates = 0;
        var errors = extraction.InvalidLines;
        foreach (var link in extraction.VlessLinks)
        {
            cancellationToken.ThrowIfCancellationRequested();
            try
            {
                var profile = profileParser.ParseVlessLink(link);
                if (!profiles.TryAdd(profile.Id, profile))
                    skippedDuplicates++;
            }
            catch (Exception ex) when (ex is ArgumentException or FormatException or InvalidOperationException)
            {
                errors++;
            }
        }

        var error = errors > 0 ? SubscriptionErrorMessages.MalformedLinks :
            profiles.Count == 0 ? SubscriptionErrorMessages.NoProfiles : null;
        return new DownloadedSubscription
        {
            Error = error,
            Profiles = profiles.Values.ToArray(),
            Headers = SubscriptionHeadersParser.Parse(fetch.Headers),
            SkippedOther = extraction.SkippedNonVlessLines,
            SkippedDuplicates = skippedDuplicates,
            ParseErrors = Enumerable.Repeat(SubscriptionErrorMessages.MalformedLinks, errors).ToArray()
        };
    }

    private SubscriptionRefreshResult Reject(SubscriptionModel subscription, DownloadedSubscription payload, string error)
    {
        if (error != SubscriptionErrorMessages.RollbackFailed)
        {
            try
            {
                subscriptionStore.Upsert(subscription with { LastError = error });
            }
            catch (Exception)
            {
                error += " " + SubscriptionErrorMessages.ErrorNotSaved;
            }
        }

        Log(LogLevel.Warn, $"Подписка не обновлена. {error}");
        return new SubscriptionRefreshResult
        {
            SubscriptionId = subscription.Id,
            Error = error,
            SkippedNonVless = payload.SkippedOther,
            SkippedDuplicates = payload.SkippedDuplicates,
            ParseErrors = payload.ParseErrors
        };
    }

    private static SubscriptionRefreshResult Superseded(string id) => new()
    {
        SubscriptionId = id,
        Superseded = true,
        Error = SubscriptionErrorMessages.Superseded
    };

    private bool ClearActiveProfileIfMissing(IReadOnlyList<VpnProfile> profiles)
    {
        var before = settingsService.GetStateForUpdate();
        var selected = before.ActiveProfileId ?? before.DisconnectedProfileId;
        if (string.IsNullOrWhiteSpace(selected) || profiles.Any(p => IdComparer.Equals(p.Id, selected)))
            return false;

        var cleared = false;
        settingsService.UpdateState(current =>
        {
            if (!IdComparer.Equals(current.ActiveProfileId ?? current.DisconnectedProfileId, selected))
                return;
            current.ActiveProfileId = null;
            current.DisconnectedProfileId = null;
            current.ProfileSelectionRequired = true;
            cleared = true;
        });
        return cleared;
    }

    private static SubscriptionModel WithHeaders(SubscriptionModel subscription, SubscriptionHeaders headers)
    {
        var serverName = SanitizeName(headers.ProfileTitle);
        var name = serverName.Length > 0 && (string.IsNullOrWhiteSpace(subscription.Name) || subscription.Name == "Подписка")
            ? serverName
            : subscription.Name;

        return subscription with
        {
            Name = name,
            UpdateIntervalHours = headers.UpdateIntervalHours ?? subscription.UpdateIntervalHours,
            UserInfo = headers.UserInfo is { } info ? new SubscriptionUserInfoModel
            {
                Upload = info.Upload,
                Download = info.Download,
                Total = info.Total,
                ExpireUtc = info.ExpireUtc,
                ExpirationKnown = info.ExpirationKnown
            } : new SubscriptionUserInfoModel()
        };
    }

    private static string StorageError(Exception ex) =>
        ex is StorageRollbackException ? SubscriptionErrorMessages.RollbackFailed : SubscriptionErrorMessages.SaveFailed;

    private void Log(LogLevel level, string message)
    {
        try { log.Append(level, AppLogSources.Subscriptions, message); }
        catch { }
    }

    private static string SanitizeName(string? name)
    {
        var value = (name ?? string.Empty).Trim();
        return value.Length > 64 ? value[..64] : value;
    }

    private sealed record RefreshRequest(SubscriptionModel Subscription);

    private sealed record DownloadedSubscription
    {
        public string? Error { get; init; }
        public IReadOnlyList<VpnProfile> Profiles { get; init; } = [];
        public SubscriptionHeaders? Headers { get; init; }
        public int SkippedOther { get; init; }
        public int SkippedDuplicates { get; init; }
        public IReadOnlyList<string> ParseErrors { get; init; } = [];
    }
}
