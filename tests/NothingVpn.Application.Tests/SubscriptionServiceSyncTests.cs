using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Infrastructure.Diagnostics;
using NothingVpn.Infrastructure.Ports;
using System.Threading.Channels;

namespace NothingVpn.Application.Tests;

public sealed class SubscriptionServiceSyncTests : IDisposable
{
    private readonly TempPaths _paths = new();

    [Fact]
    public async Task RefreshAll_OversizedResponseKeepsOldProfilesAndContinuesWithNextSubscription()
    {
        var profiles = new ProfileStorePort(_paths);
        profiles.Upsert(new VpnProfile { Id = "saved", SubscriptionId = "bad", Host = "saved.example" });
        var subscriptions = new SubscriptionStorePort(_paths);
        subscriptions.Upsert(new SubscriptionModel { Id = "bad", Url = "https://bad.example/list", Enabled = true });
        subscriptions.Upsert(new SubscriptionModel { Id = "good", Url = "https://good.example/list", Enabled = true });
        var settings = new InMemorySettingsService();
        settings.GetState().ActiveProfileId = "saved";
        var fetcher = new SubscriptionHttpFetcher(_ => new SubscriptionResponseHandler(), TimeSpan.FromSeconds(5));
        var service = new SubscriptionService(subscriptions, fetcher, profiles, new FakeProfileParserPort(), settings, NewLog());

        var results = await service.RefreshAllDueAsync();

        Assert.False(results.Single(r => r.SubscriptionId == "bad").Success);
        Assert.True(results.Single(r => r.SubscriptionId == "good").Success);
        Assert.Contains(profiles.Load(), p => p.Id == "saved" && p.SubscriptionId == "bad");
        Assert.Contains(profiles.Load(), p => p.SubscriptionId == "good" && p.Host == "new.example");
        Assert.Equal("saved", settings.GetState().ActiveProfileId);
    }

    private sealed class SubscriptionResponseHandler : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            HttpContent content = request.RequestUri!.Host == "bad.example"
                ? new ByteArrayContent(new byte[SubscriptionHttpFetcher.MaximumBodyBytes + 1])
                : new StringContent("vless://11111111-1111-1111-1111-111111111111@new.example:443?security=tls&type=tcp#Node");
            return Task.FromResult(new HttpResponseMessage(System.Net.HttpStatusCode.OK) { Content = content });
        }
    }

    [Fact]
    public async Task Refresh_ReplacesStaleProfiles_AndKeepsManual()
    {
        var profileStore = new ProfileStorePort(_paths);
        var subscriptionStore = new SubscriptionStorePort(_paths);
        var fetcher = new FakeSubscriptionFetcher(
            """
            vless://11111111-1111-1111-1111-111111111111@host1.example:443?encryption=none&security=tls&type=tcp#node1
            """);

        var manual = new VpnProfile
        {
            Id = "manual1",
            Name = "Manual",
            Uuid = "22222222-2222-2222-2222-222222222222",
            Host = "manual.example",
            Port = 443,
            Type = "tcp",
            Security = "tls",
            Encryption = "none"
        };
        profileStore.Upsert(manual);

        var subscription = subscriptionStore.Upsert(new SubscriptionModel
        {
            Id = "sub1",
            Name = "Test Sub",
            Url = "https://example.com/sub/token",
            Enabled = true
        });

        var stale = new VpnProfile
        {
            Id = "stale1",
            SubscriptionId = subscription.Id,
            Name = "Stale",
            Uuid = "33333333-3333-3333-3333-333333333333",
            Host = "stale.example",
            Port = 443,
            Type = "tcp",
            Security = "tls",
            Encryption = "none"
        };
        profileStore.Upsert(stale);

        var settings = new InMemorySettingsService();
        settings.GetState().ActiveProfileId = stale.Id;

        var parser = new FakeProfileParserPort();
        var service = new SubscriptionService(
            subscriptionStore,
            fetcher,
            profileStore,
            parser,
            settings,
            NewLog());

        var result = await service.RefreshAsync(subscription.Id);

        Assert.True(result.Success);
        Assert.Equal(1, result.Added + result.Updated);
        Assert.True(result.Removed >= 0);

        var profiles = profileStore.Load();
        Assert.Contains(profiles, p => p.Id == manual.Id && p.SubscriptionId is null);
        Assert.DoesNotContain(profiles, p => p.Id == stale.Id);
        Assert.Contains(profiles, p => p.SubscriptionId == subscription.Id && p.Host == "host1.example");
        Assert.Null(settings.GetState().ActiveProfileId);
        Assert.True(result.ActiveProfileCleared);
    }

    [Fact]
    public async Task Refresh_Success_WritesCountsToLog_WithoutUrlOrUuid()
    {
        var (service, log, subscription) = CreateForLog(new FakeSubscriptionFetcher(
            "vless://11111111-1111-1111-1111-111111111111@host1.example:443?security=reality&pbk=PUBLICKEY&sid=abcd#node1"));

        var result = await service.RefreshAsync(subscription.Id);

        Assert.True(result.Success);
        var text = log.SnapshotText(LogLevel.Trace);
        Assert.Contains("[app/subscriptions] Подписка обновлена. Добавлено 1, обновлено 0, удалено 0.", text);
        AssertNoSecrets(text);
    }

    [Fact]
    public async Task Refresh_Failure_WritesErrorToLog_WithoutUrlOrHost()
    {
        var (service, log, subscription) = CreateForLog(
            new FailingFetcher("No such host is known. (secret-host.example:443) https://secret-host.example/sub/TOKEN123"));

        var result = await service.RefreshAsync(subscription.Id);

        Assert.False(result.Success);
        var text = log.SnapshotText(LogLevel.Warn);
        Assert.Contains("[WARN] [app/subscriptions] Подписка не обновлена. Не удалось загрузить подписку.", text);
        AssertNoSecrets(text);
    }

    [Fact]
    public async Task RefreshAllDue_WritesSummary()
    {
        var (service, log, _) = CreateForLog(new FailingFetcher("HTTP 500"));

        await service.RefreshAllDueAsync();

        Assert.Contains("Автообновление подписок: успешно 0, с ошибкой 1.", log.SnapshotText(LogLevel.Trace));
    }

    [Fact]
    public async Task Refresh_SubscriptionNamedWithItsUrl_DoesNotLeakUrl()
    {
        var (service, log, subscription) = CreateForLog(new FailingFetcher("HTTP 404"), name: "https://secret-host.example/s/TOKEN123");

        await service.RefreshAsync(subscription.Id);

        AssertNoSecrets(log.SnapshotText(LogLevel.Trace));
    }

    private static void AssertNoSecrets(string text)
    {
        Assert.DoesNotContain("secret-host", text);
        Assert.DoesNotContain("TOKEN123", text);
        Assert.DoesNotContain("11111111-1111", text);
        Assert.DoesNotContain("PUBLICKEY", text);
        Assert.DoesNotContain("host1.example", text);
    }

    [Theory]
    [InlineData("vles", 1)]
    [InlineData("vless://not-a-uuid@host.example:443", 1)]
    [InlineData("vless://11111111-1111-1111-1111-111111111111@host.example:443?type=broken", 1)]
    [InlineData("\uFFFD", 1)]
    public async Task Refresh_RejectsMalformedListAndPreservesLastGoodData(string broken, int parseErrors)
    {
        var fetcher = new ControlledFetcher();
        var (service, settings) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        await Complete(service, fetcher, subscription.Id, Response(Link("old")));
        var old = Assert.Single(new ProfileStorePort(_paths).Load());
        var lastGood = service.GetSubscription(subscription.Id)!.LastSyncUtc;
        settings.GetState().ActiveProfileId = old.Id;

        var result = await Complete(service, fetcher, subscription.Id, Response(Link("new") + "\n" + broken));

        Assert.False(result.Success);
        Assert.Equal(parseErrors, result.ParseErrors.Count);
        Assert.Equal(old.Id, Assert.Single(new ProfileStorePort(_paths).Load()).Id);
        Assert.Equal(old.Id, settings.GetState().ActiveProfileId);
        Assert.Equal(lastGood, service.GetSubscription(subscription.Id)!.LastSyncUtc);
    }

    [Theory]
    [InlineData(206, false)]
    [InlineData(200, true)]
    [InlineData(503, false)]
    public async Task Refresh_NonFullHttpResponse_DoesNotChangeProfiles(int statusCode, bool contentRange)
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        await Complete(service, fetcher, subscription.Id, Response(Link("old")));
        var response = new SubscriptionFetchResult
        {
            StatusCode = statusCode,
            Success = true,
            Body = Link("new"),
            Headers = contentRange ? new Dictionary<string, string> { ["content-range"] = "bytes 0-90/800" } : new Dictionary<string, string>()
        };

        var result = await Complete(service, fetcher, subscription.Id, response);

        Assert.False(result.Success);
        Assert.Equal("old.example", Assert.Single(new ProfileStorePort(_paths).Load()).Host);
    }

    [Theory]
    [InlineData("")]
    [InlineData("# заголовок\nvmess://ignored")]
    [InlineData("bad base64!")]
    public async Task Refresh_NoSupportedProfiles_DoesNotRemoveExisting(string body)
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        await Complete(service, fetcher, subscription.Id, Response(Link("old")));

        Assert.False((await Complete(service, fetcher, subscription.Id, Response(body))).Success);
        Assert.Equal("old.example", Assert.Single(new ProfileStorePort(_paths).Load()).Host);
    }

    [Fact]
    public async Task Refresh_Base64MixedList_CountsUniqueNodesAndAllowsNormalRotation()
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        await Complete(service, fetcher, subscription.Id, Response(List("a", "b", "c")));
        var mixed = "# Комментарий https://host.example\n" + List("a", "b", "d") + "\n" + Link("d", "duplicate") + "\nvmess://ignored";
        var encoded = Convert.ToBase64String(System.Text.Encoding.UTF8.GetBytes(mixed));

        var result = await Complete(service, fetcher, subscription.Id, Response(encoded));

        Assert.True(result.Success);
        Assert.Equal(1, result.Added);
        Assert.Equal(2, result.Updated);
        Assert.Equal(1, result.Removed);
        Assert.Equal(1, result.SkippedNonVless);
        Assert.Equal(1, result.SkippedDuplicates);
        Assert.Equal("d", Assert.Single(new ProfileStorePort(_paths).Load(), p => p.Host == "d.example").Name);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Refresh_ShrinkNeedsSecondMatchingResponse(bool confirmed)
    {
        var fetcher = new ControlledFetcher();
        var (service, settings) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        await Complete(service, fetcher, subscription.Id, Response(List("a", "b", "c", "d")));
        var selected = Assert.Single(new ProfileStorePort(_paths).Load(), p => p.Name == "b");
        settings.GetState().ActiveProfileId = selected.Id;
        var lastGood = service.GetSubscription(subscription.Id)!.LastSyncUtc;

        var pending = service.RefreshAsync(subscription.Id);
        (await fetcher.Next()).Response.SetResult(Response(Link("a")));
        var verification = await fetcher.Next();
        Assert.Equal(4, new ProfileStorePort(_paths).Load().Count);
        verification.Response.SetResult(Response(Link(confirmed ? "a" : "e")));
        var result = await pending;

        Assert.Equal(confirmed, result.Success);
        Assert.Equal(confirmed ? 1 : 4, new ProfileStorePort(_paths).Load().Count);
        Assert.Equal(confirmed ? null : selected.Id, settings.GetState().ActiveProfileId);
        if (!confirmed)
        {
            Assert.Equal(lastGood, service.GetSubscription(subscription.Id)!.LastSyncUtc);
            Assert.True((await Complete(service, fetcher, subscription.Id, Response(List("a", "b", "c", "d", "e")))).Success);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task NewestRefreshWins_WithDelayedOldResult(bool oldFails)
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");

        var older = service.RefreshAsync(subscription.Id);
        var first = await fetcher.Next();
        var newer = service.RefreshAsync(subscription.Id);
        (await fetcher.Next()).Response.SetResult(Response(Link("new")));
        Assert.True((await newer).Success);
        first.Response.SetResult(oldFails ? new SubscriptionFetchResult { StatusCode = 503 } : Response(Link("old")));

        Assert.True((await older).Superseded);
        Assert.Equal("new.example", Assert.Single(new ProfileStorePort(_paths).Load()).Host);
        Assert.Null(service.GetSubscription(subscription.Id)!.LastError);
    }

    [Fact]
    public async Task EditAndDelete_InvalidateInFlightResponses_WithoutRemovingManualProfile()
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var subscription = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        await Complete(service, fetcher, subscription.Id, Response(Link("a")));
        var manual = new ProfileService(new ProfileStorePort(_paths), new ProfileParserPort());

        var oldRequest = service.RefreshAsync(subscription.Id);
        var started = await fetcher.Next();
        var edited = service.AddOrUpdate(subscription.Id, "Edited", "https://example.test/b", enabled: false);
        manual.ImportFromVlessLink(Link("a", "manual"));
        started.Response.SetResult(Response(Link("late")));
        Assert.True((await oldRequest).Superseded);
        Assert.Null(service.GetSubscription(subscription.Id)!.LastSyncUtc);
        Assert.Equal("Edited", service.GetSubscription(subscription.Id)!.Name);
        Assert.False(service.GetSubscription(subscription.Id)!.Enabled);

        var pendingDelete = service.RefreshAsync(edited.Id);
        var deleting = await fetcher.Next();
        Assert.Equal(edited.Url, deleting.Url);
        service.Delete(edited.Id);
        deleting.Response.SetResult(Response(Link("late")));
        Assert.True((await pendingDelete).Superseded);
        Assert.Null(service.GetSubscription(edited.Id));
        Assert.Equal("manual", Assert.Single(new ProfileStorePort(_paths).Load()).Name);
    }

    [Fact]
    public async Task DueQueue_RechecksWaitingSubscriptionsAfterEachDownload()
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var first = service.AddOrUpdate(null, "First", "https://example.test/a");
        var removed = service.AddOrUpdate(null, "Removed", "https://example.test/b");
        var disabled = service.AddOrUpdate(null, "Disabled", "https://example.test/c");
        var last = service.AddOrUpdate(null, "Last", "https://example.test/d");

        var queue = service.RefreshAllDueAsync();
        var started = await fetcher.Next();
        Assert.Equal(first.Url, started.Url);
        service.Delete(removed.Id);
        service.AddOrUpdate(disabled.Id, disabled.Name, disabled.Url, enabled: false);
        started.Response.SetResult(new SubscriptionFetchResult { StatusCode = 503 });
        var next = await fetcher.Next();
        Assert.Equal(last.Url, next.Url);
        next.Response.SetResult(Response(Link("last")));

        var results = await queue;
        Assert.Equal(new[] { first.Id, last.Id }, results.Select(result => result.SubscriptionId));
        Assert.False(results[0].Success);
        Assert.True(results[1].Success);
    }

    [Fact]
    public async Task DueQueue_Cancellation_DoesNotSaveErrorOrStartNextDownload()
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var first = service.AddOrUpdate(null, "First", "https://example.test/a");
        service.AddOrUpdate(null, "Last", "https://example.test/b");
        await Complete(service, fetcher, first.Id, Response(Link("first")));
        var successful = service.GetSubscription(first.Id)!;
        new SubscriptionStorePort(_paths).Upsert(successful with { LastSyncUtc = DateTimeOffset.UtcNow.AddDays(-2) });
        var lastSuccess = service.GetSubscription(first.Id)!.LastSyncUtc;

        using var cancel = new CancellationTokenSource();
        var queue = service.RefreshAllDueAsync(cancel.Token);
        await fetcher.Next();
        cancel.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => queue);
        Assert.False(fetcher.HasPending);
        Assert.Equal(lastSuccess, service.GetSubscription(first.Id)!.LastSyncUtc);
        Assert.Null(service.GetSubscription(first.Id)!.LastError);
        Assert.Equal("first.example", Assert.Single(new ProfileStorePort(_paths).Load()).Host);
    }

    [Fact]
    public async Task RenameKeepsMetadata_ChangingUrlResetsIt_AndDoesNotDeleteProfiles()
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var sub = service.AddOrUpdate(null, "First", "https://example.test/Path?token=X");
        var headers = new Dictionary<string, string>
        {
            ["Subscription-Userinfo"] = "upload=1; download=2; total=100; expire=0",
            ["Profile-Update-Interval"] = "600"
        };
        Assert.True((await Complete(service, fetcher, sub.Id, Response(Link("old"), headers))).Success);
        var before = service.GetSubscription(sub.Id)!;
        var renamed = service.AddOrUpdate(sub.Id, "New name", "https://EXAMPLE.test:443/Path?token=X");
        Assert.Equal(before.LastSyncUtc, renamed.LastSyncUtc);
        Assert.Equal(600, renamed.UpdateIntervalHours);
        Assert.Equal(100, renamed.UserInfo.Total);
        Assert.True(renamed.UserInfo.ExpirationKnown);

        var other = service.AddOrUpdate(null, "Other", "https://example.test/Path?token=x");
        Assert.Throws<InvalidOperationException>(() => service.AddOrUpdate(null, "Duplicate", "https://example.test/Path?token=X"));
        Assert.Throws<InvalidOperationException>(() => service.AddOrUpdate(other.Id, "Duplicate", "https://example.test/Path?token=X"));
        service.AddOrUpdate(null, "Different path", "https://example.test/path?token=X");
        var changed = service.AddOrUpdate(sub.Id, "New name", "https://example.test/Changed", useSystemProxy: true);
        Assert.Null(changed.LastSyncUtc);
        Assert.Null(changed.LastError);
        Assert.Equal(24, changed.UpdateIntervalHours);
        Assert.Null(changed.UserInfo.Total);
        Assert.True(service.GetSubscription(sub.Id)!.UseSystemProxy);
        Assert.Equal("old.example", Assert.Single(new ProfileStorePort(_paths).Load()).Host);
    }

    [Fact]
    public async Task Refresh_ReplacesMissingOrInvalidServerStatisticsWithUnknown()
    {
        var fetcher = new ControlledFetcher();
        var (service, _) = CreateService(fetcher);
        var sub = service.AddOrUpdate(null, "Feed", "https://example.test/a");
        var headers = new Dictionary<string, string> { ["Subscription-Userinfo"] = "upload=123; download=231; total=0; expire=0" };
        Assert.True((await Complete(service, fetcher, sub.Id, Response(Link("a"), headers))).Success);
        Assert.Equal(0, service.GetSubscription(sub.Id)!.UserInfo.Total);

        headers["Subscription-Userinfo"] = "upload=-5; download=9223372036854775808; expire=1700000000000; unknown=12";
        Assert.True((await Complete(service, fetcher, sub.Id, Response(Link("a"), headers))).Success);
        var invalid = service.GetSubscription(sub.Id)!.UserInfo;
        Assert.Null(invalid.Upload);
        Assert.Null(invalid.Download);
        Assert.False(invalid.ExpirationKnown);

        Assert.True((await Complete(service, fetcher, sub.Id, Response(Link("a")))).Success);
        Assert.Null(service.GetSubscription(sub.Id)!.UserInfo.Total);
    }

    private (SubscriptionService Service, InMemorySettingsService Settings) CreateService(ISubscriptionFetcherPort fetcher)
    {
        var settings = new InMemorySettingsService();
        return (new SubscriptionService(new SubscriptionStorePort(_paths), fetcher, new ProfileStorePort(_paths),
            new ProfileParserPort(), settings, NewLog()), settings);
    }

    private static async Task<SubscriptionRefreshResult> Complete(SubscriptionService service, ControlledFetcher fetcher,
        string id, SubscriptionFetchResult response)
    {
        var refresh = service.RefreshAsync(id);
        (await fetcher.Next()).Response.SetResult(response);
        return await refresh;
    }

    private static string Link(string host, string? name = null) =>
        $"vless://11111111-1111-1111-1111-111111111111@{host}.example:443?type=tcp&security=tls#{name ?? host}";

    private static string List(params string[] hosts) => string.Join("\n", hosts.Select(host => Link(host)));

    private static SubscriptionFetchResult Response(string body, IReadOnlyDictionary<string, string>? headers = null) =>
        new() { Body = body, Success = true, StatusCode = 200, Headers = headers ?? new Dictionary<string, string>() };

    public void Dispose() => _paths.Dispose();

    private sealed class ControlledFetcher : ISubscriptionFetcherPort
    {
        private readonly Channel<Request> _requests = Channel.CreateUnbounded<Request>();
        public bool HasPending => _requests.Reader.TryPeek(out _);

        public Task<SubscriptionFetchResult> FetchAsync(string url, bool useSystemProxy = false, CancellationToken cancellationToken = default)
        {
            var response = new TaskCompletionSource<SubscriptionFetchResult>(TaskCreationOptions.RunContinuationsAsynchronously);
            Assert.True(_requests.Writer.TryWrite(new Request(url, response)));
            return response.Task.WaitAsync(cancellationToken);
        }

        public Task<Request> Next() => _requests.Reader.ReadAsync().AsTask().WaitAsync(TimeSpan.FromSeconds(5));

        public sealed record Request(string Url, TaskCompletionSource<SubscriptionFetchResult> Response);
    }

    private sealed class TempPaths : IAppPathsPort, IDisposable
    {
        private readonly string _root = Path.Combine(Path.GetTempPath(), "NothingVpn.Tests", Guid.NewGuid().ToString("N"));

        public AppPathsModel Get() => new()
        {
            BaseDir = _root,
            ConfigsDir = Path.Combine(_root, "configs"),
            RuleSetsDir = Path.Combine(_root, "rulesets"),
            LogsDir = Path.Combine(_root, "logs"),
            ProfilesJsonPath = Path.Combine(_root, "profiles.json"),
            SubscriptionsJsonPath = Path.Combine(_root, "subscriptions.json"),
            StateJsonPath = Path.Combine(_root, "state.json")
        };

        public void Dispose()
        {
            if (Directory.Exists(_root))
                Directory.Delete(_root, recursive: true);
        }
    }

    private (SubscriptionService Service, LogPort Log, SubscriptionModel Subscription) CreateForLog(
        ISubscriptionFetcherPort fetcher,
        string name = "Моя подписка")
    {
        var subscriptions = new SubscriptionStorePort(_paths);
        var subscription = subscriptions.Upsert(new SubscriptionModel
        {
            Id = "sub1",
            Name = name,
            Url = "https://secret-host.example/s/TOKEN123",
            Enabled = true
        });
        var log = NewLog();
        var service = new SubscriptionService(
            subscriptions,
            fetcher,
            new ProfileStorePort(_paths),
            new FakeProfileParserPort(),
            new InMemorySettingsService(),
            log);
        return (service, log, subscription);
    }

    private static LogPort NewLog() => new(new InMemoryLogStore());

    private sealed class FailingFetcher(string error) : ISubscriptionFetcherPort
    {
        public Task<SubscriptionFetchResult> FetchAsync(string url, bool useSystemProxy = false, CancellationToken cancellationToken = default) =>
            Task.FromException<SubscriptionFetchResult>(new HttpRequestException(error));
    }

    private sealed class FakeSubscriptionFetcher(string body) : ISubscriptionFetcherPort
    {
        public Task<SubscriptionFetchResult> FetchAsync(string url, bool useSystemProxy = false, CancellationToken cancellationToken = default)
        {
            var headers = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
            {
                ["Subscription-Userinfo"] = "upload=10; download=20; total=100; expire=0",
                ["Profile-Update-Interval"] = "6"
            };
            return Task.FromResult(new SubscriptionFetchResult
            {
                Success = true,
                StatusCode = 200,
                Body = body,
                Headers = headers
            });
        }
    }

    private sealed class FakeProfileParserPort : IProfileParserPort
    {
        public VpnProfile ParseVlessLink(string link)
        {
            var uri = new Uri(link.Trim());
            return new VpnProfile
            {
                Id = "id-" + uri.Host,
                Name = string.IsNullOrWhiteSpace(uri.Fragment) ? uri.Host : uri.Fragment.TrimStart('#'),
                Uuid = uri.UserInfo,
                Host = uri.Host,
                Port = uri.Port,
                Type = "tcp",
                Security = "tls",
                Encryption = "none"
            };
        }
    }

    private sealed class InMemorySettingsService : ISettingsService
    {
        public event EventHandler<AppStateModel>? StateChanged;
        private readonly AppStateModel _state = new();
        public AppStateModel GetState() => _state;
        public void UpdateState(Action<AppStateModel> update)
        {
            update(_state);
            StateChanged?.Invoke(this, _state);
        }
        public void UpdateMode(ConnectionMode mode) => _state.Mode = mode;
        public void UpdateDns(DnsMode mode, string dohServer, string dohPath, string dohSni, DnsDetour detour) { }
        public void UpdateTunSettings(TunSettings settings) { }
        public void UpdateProxySettings(ProxyConnectionSettings settings) { }
        public void UpdateRuleSets(IReadOnlyCollection<UserRuleSetModel> ruleSets) { }
        public void UpdateTunApps(IReadOnlyCollection<string> paths) { }
    }
}
