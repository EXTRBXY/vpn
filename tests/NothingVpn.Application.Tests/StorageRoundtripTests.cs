using System.Collections;
using System.Reflection;
using System.Text.Json;
using System.Text.Json.Serialization;
using NothingVpn.Domain.Models;
using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Infrastructure.Ports;
using NothingVpn.Infrastructure.Store;

namespace NothingVpn.Application.Tests;

/// <summary>
/// Характеризационные тесты хранения: каждое поле Application-модели проходит через DPAPI-файл и обратно
/// без потерь. Новое свойство модели роняет тест покрытия, пока его не заполнят здесь; после этого roundtrip
/// упадёт, если поле не сохраняется (нет [JsonPropertyName] или не проброшено через SubscriptionRecord).
/// </summary>
public sealed partial class StorageRoundtripTests : IDisposable
{
    private readonly string _root = Path.Combine(
        Path.GetTempPath(),
        "NothingVpn.Tests",
        Guid.NewGuid().ToString("N"));

    [Fact]
    public void StateStorePort_RoundtripsEveryField()
    {
        var port = new StateStorePort(new FakeAppPathsPort(_root));
        var state = FilledState();

        port.Save(state);
        var loaded = port.Load();

        Assert.Equal(Serialize(state), Serialize(loaded));
    }

    [Fact]
    public void ProfileStorePort_RoundtripsEveryField()
    {
        var port = new ProfileStorePort(new FakeAppPathsPort(_root));
        var profile = FilledProfile();

        port.Upsert(profile);
        var loaded = Assert.Single(port.Load());

        Assert.Equal(Serialize(profile), Serialize(loaded));
    }

    [Fact]
    public void SubscriptionStorePort_RoundtripsEveryField()
    {
        var port = new SubscriptionStorePort(new FakeAppPathsPort(_root));
        var subscription = FilledSubscription();

        port.Upsert(subscription);
        var loaded = Assert.Single(port.Load());

        Assert.Equal(Serialize(subscription), Serialize(loaded));
    }

    [Fact]
    public void FilledSamples_SetEveryPublicPropertyToNonDefaultValue()
    {
        var missing = new List<string>();
        CollectDefaultValuedProperties(FilledState(), new AppStateModel(), nameof(AppStateModel), missing);
        CollectDefaultValuedProperties(FilledProfile(), new VpnProfile(), nameof(VpnProfile), missing);
        CollectDefaultValuedProperties(FilledSubscription(), new SubscriptionModel(), nameof(SubscriptionModel), missing);

        Assert.True(
            missing.Count == 0,
            "Fill these properties with unique non-default values in StorageRoundtripTests: " +
            string.Join(", ", missing));
    }

    [Fact]
    public void StoredModels_DeclareJsonNamesExplicitly()
    {
        // state.json и profiles.json сериализуют Application-модели напрямую: имя JSON-свойства должно
        // быть зафиксировано атрибутом, чтобы переименование свойства в C# не меняло формат на диске.
        var missing = new[] { typeof(AppStateModel), typeof(UserRuleSetModel), typeof(DomainExceptionModel), typeof(ProxySettingsSnapshotModel), typeof(VpnProfile) }
            .SelectMany(type => PublicProperties(type)
                .Where(p => p.GetCustomAttribute<JsonPropertyNameAttribute>() is null)
                .Select(p => $"{type.Name}.{p.Name}"))
            .ToList();

        Assert.True(missing.Count == 0, "Add [JsonPropertyName] to: " + string.Join(", ", missing));
    }

    [Fact]
    public void SubscriptionModel_HasSameFieldsAsSubscriptionRecord()
    {
        // SubscriptionRecord хранит UserInfo плоско.
        var modelNames = PropertyNames(typeof(SubscriptionModel))
            .Where(n => n != nameof(SubscriptionModel.UserInfo))
            .Concat(PropertyNames(typeof(SubscriptionUserInfoModel)))
            .Order(StringComparer.Ordinal);
        Assert.Equal(modelNames, PropertyNames(typeof(SubscriptionRecord)).Order(StringComparer.Ordinal));
    }

    private static AppStateModel FilledState() => new()
    {
        DomainExceptions = [new() { Domain = "hitmos.fm", IncludeSubdomains = false, Enabled = false }],
        ActiveProfileId = "state-active-profile",
        DisconnectedProfileId = "state-disconnected-profile",
        ProfileSelectionRequired = true,
        Mode = ConnectionMode.TunApps,
        TunAppProcessPaths = [@"C:\Apps\one.exe", @"D:\Apps\two.exe"],
        UserRuleSets =
        [
            // Все встроенные наборы присутствуют, иначе Load допишет их и сравнение станет неочевидным.
            new UserRuleSetModel
            {
                Tag = "geosite-category-ru",
                Name = "rs-name-1",
                FileName = "geosite-category-ru.srs",
                Enabled = false,
                Action = RuleSetAction.Block,
                BuiltinId = "sing-geosite:category-ru",
                RemoteEtag = "\"etag-1\"",
                LastDownloadedUtc = new DateTimeOffset(2026, 1, 2, 3, 4, 5, TimeSpan.FromHours(3))
            },
            new UserRuleSetModel
            {
                Tag = "geosite-category-ru-ads",
                Name = "rs-name-2",
                FileName = "geosite-category-ru@ads.srs",
                Enabled = true,
                Action = RuleSetAction.Block,
                BuiltinId = "sing-geosite:category-ru-ads",
                RemoteEtag = "\"etag-2\"",
                LastDownloadedUtc = new DateTimeOffset(2026, 2, 3, 4, 5, 6, TimeSpan.Zero)
            },
            new UserRuleSetModel
            {
                Tag = "geoip-ru",
                Name = "rs-name-3",
                FileName = "geoip-ru.srs",
                Enabled = true,
                Action = RuleSetAction.Direct,
                BuiltinId = "sing-geoip:ru"
            },
            new UserRuleSetModel
            {
                Tag = "user-ruleset-aaaaaaaaaaaa",
                Name = "rs-name-4",
                FileName = "user-list.srs",
                Enabled = false,
                Action = RuleSetAction.Block
            }
        ],
        LocalMixedPort = 21080,
        ProxyWasEnabledByUs = true,
        PreviousProxySettings = new ProxySettingsSnapshotModel
        {
            ProxyEnable = true,
            ProxyServer = "corp-proxy:3128",
            ProxyOverride = "<local>;intranet.*"
        },
        ProxyOverride = "localhost;10.*",
        TunInterfaceName = "StateIface",
        TunAddressCidr = "10.123.0.1/30",
        TunMtu = 1400,
        TunStack = TunStack.Gvisor,
        TunAutoRoute = false,
        TunStrictRoute = false,
        DnsMode = DnsMode.System,
        DohServer = "9.9.9.9",
        DohPath = "/state-dns-query",
        DohSni = "dns.quad9.net",
        DnsDetour = DnsDetour.Proxy,
        XhttpXmuxMaxConcurrency = "1-2",
        XhttpXmuxMaxConnections = "3",
        XhttpXmuxCMaxReuseTimes = "4-5",
        XhttpXmuxHMaxRequestTimes = "6-7",
        XhttpXmuxHMaxReusableSecs = "8-9",
        DebugLogs = true,
        SingBoxLogLevel = LogLevel.Debug,
        CloseBehavior = AppCloseBehavior.Exit,
        UpdateDismissedModalForTag = "v9.8.7",
        LastRecordedAppSemver = "1.2.3",
        UpdateLastCheckUtc = new DateTimeOffset(2026, 3, 4, 5, 6, 7, TimeSpan.FromHours(-5)),
        BuiltinRuleSetsAutoUpdate = false,
        BuiltinRuleSetsUpdateIntervalHours = 48,
        BuiltinRuleSetsLastAutoUpdateUtc = new DateTimeOffset(2026, 4, 5, 6, 7, 8, TimeSpan.FromHours(2))
    };

    private static VpnProfile FilledProfile() => new()
    {
        Id = "profile-id-0001",
        SubscriptionId = "profile-subscription-id",
        Name = "profile-name",
        Uuid = "12345678-9abc-def0-1234-56789abcdef0",
        Host = "profile-host.example",
        Port = 8443,
        Engine = OutboundEngine.Xray,
        Type = "grpc",
        Security = "reality",
        Encryption = "profile-encryption",
        Sni = "profile-sni.example",
        Alpn = ["h2", "http/1.1"],
        Fingerprint = "profile-fp",
        Flow = "profile-flow",
        RealityPublicKey = "profile-pbk",
        RealityShortId = "profile-sid",
        WsPath = "/profile-ws-path",
        WsHost = "profile-ws-host.example",
        GrpcServiceName = "profile-grpc-service",
        XhttpPath = "/profile-xhttp-path",
        XhttpHost = "profile-xhttp-host.example",
        XhttpMode = XhttpMode.PacketUp,
        XhttpExtra = new XhttpExtraModel
        {
            Headers = new Dictionary<string, string> { ["X-Profile"] = "profile-header" },
            XPaddingBytes = "10-20",
            XPaddingObfsMode = true,
            XPaddingKey = "profile-padding-key",
            XPaddingHeader = "X-Profile-Padding",
            XPaddingPlacement = "profile-padding-placement",
            XPaddingMethod = "profile-padding-method",
            UplinkHttpMethod = "PUT",
            SessionIdPlacement = "profile-session-placement",
            SessionIdKey = "profile-session-key",
            SessionIdTable = "profile-session-table",
            SessionIdLength = "21-22",
            SeqPlacement = "profile-seq-placement",
            SeqKey = "profile-seq-key",
            UplinkDataPlacement = "profile-data-placement",
            UplinkDataKey = "profile-data-key",
            UplinkChunkSize = "23-24",
            NoGrpcHeader = true,
            ScMaxEachPostBytes = "25-26",
            ScMinPostsIntervalMs = "27-28",
            Xmux = new XmuxModel
            {
                MaxConcurrency = "31-32",
                MaxConnections = "2",
                CMaxReuseTimes = "33-34",
                HMaxRequestTimes = "35-36",
                HMaxReusableSecs = "37-38",
                HKeepAlivePeriod = 30
            }
        },
        ExtraQuery = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
        {
            ["ech"] = "profile-ech",
            ["custom"] = "profile-custom"
        }
    };

    private static SubscriptionModel FilledSubscription() => new()
    {
        Id = "subscription-id-0001",
        Name = "subscription-name",
        Url = "https://subscription.example/path?token=abc",
        Enabled = false,
        UseSystemProxy = true,
        LastSyncUtc = new DateTimeOffset(2026, 4, 5, 6, 7, 8, TimeSpan.FromHours(7)),
        LastError = "subscription-last-error",
        UpdateIntervalHours = 12,
        UserInfo = new SubscriptionUserInfoModel
        {
            Upload = 1_111_111_111,
            Download = 2_222_222_222,
            Total = 3_333_333_333,
            ExpireUtc = new DateTimeOffset(2027, 5, 6, 7, 8, 9, TimeSpan.Zero),
            ExpirationKnown = true
        }
    };

    private static void CollectDefaultValuedProperties(object filled, object defaults, string path, List<string> missing)
    {
        foreach (var property in PublicProperties(filled.GetType()))
        {
            var name = $"{path}.{property.Name}";
            var filledValue = property.GetValue(filled);
            var defaultValue = property.GetValue(defaults);

            if (filledValue is null)
            {
                missing.Add(name);
                continue;
            }

            var type = property.PropertyType;
            if (IsNestedModel(type))
            {
                CollectDefaultValuedProperties(filledValue, Activator.CreateInstance(type)!, name, missing);
                continue;
            }

            if (filledValue is IEnumerable items and not string)
            {
                var list = items.Cast<object>().ToList();
                if (list.Count == 0)
                {
                    missing.Add(name);
                    continue;
                }

                var elementType = list[0].GetType();
                if (IsNestedModel(elementType))
                {
                    var template = Activator.CreateInstance(elementType)!;
                    foreach (var elementProperty in PublicProperties(elementType))
                    {
                        if (!list.Any(item => !IsSameValue(elementProperty.GetValue(item), elementProperty.GetValue(template))))
                            missing.Add($"{name}[].{elementProperty.Name}");
                    }
                }

                continue;
            }

            if (IsSameValue(filledValue, defaultValue))
                missing.Add(name);
        }
    }

    private static bool IsNestedModel(Type type) =>
        type.IsClass && type != typeof(string) && type.Namespace == typeof(AppStateModel).Namespace;

    private static bool IsSameValue(object? left, object? right) => Equals(left, right);

    private static IEnumerable<string> PropertyNames(Type type) => PublicProperties(type).Select(p => p.Name);

    private static IEnumerable<PropertyInfo> PublicProperties(Type type) =>
        type.GetProperties(BindingFlags.Public | BindingFlags.Instance).Where(p => p.CanRead && p.CanWrite);

    private static string Serialize<T>(T value) =>
        JsonSerializer.Serialize(value, new JsonSerializerOptions { WriteIndented = true });

    public void Dispose()
    {
        if (Directory.Exists(_root))
            Directory.Delete(_root, recursive: true);
    }

    private sealed class FakeAppPathsPort(string root) : IAppPathsPort
    {
        public AppPathsModel Get() => new()
        {
            BaseDir = root,
            ConfigsDir = Path.Combine(root, "configs"),
            RuleSetsDir = Path.Combine(root, "rulesets"),
            LogsDir = Path.Combine(root, "logs"),
            ProfilesJsonPath = Path.Combine(root, "profiles.json"),
            SubscriptionsJsonPath = Path.Combine(root, "subscriptions.json"),
            StateJsonPath = Path.Combine(root, "state.json")
        };
    }
}
