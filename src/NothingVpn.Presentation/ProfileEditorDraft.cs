using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Globalization;
using System.Runtime.CompilerServices;
using NothingVpn.Application.Models;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Domain.Policies;

namespace NothingVpn.Presentation;

/// <summary>
/// Черновик окна профиля. Собирает <see cref="VpnProfile"/> для существующего форматтера ссылки:
/// поля невыбранного транспорта и flow вне TCP+TLS/REALITY в ссылку не попадают.
/// </summary>
public sealed class ProfileEditorDraft : INotifyPropertyChanged
{
    private const string VisionFlow = "xtls-rprx-vision";

    private static readonly string[] KnownFingerprints =
    [
        "chrome", "firefox", "safari", "ios", "android", "edge", "qq", "random", "randomized"
    ];

    private string _name = "";
    private string _linkText = "";
    private string _host = "";
    private string _port = "443";
    private string _uuid = "";
    private OutboundEngine _engine = OutboundEnginePolicy.DefaultPreference;
    private string _transport = "tcp";
    private string _wsPath = "";
    private string _wsHost = "";
    private string _grpcServiceName = "";
    private string _xhttpPath = "";
    private string _xhttpHost = "";
    private XhttpMode _xhttpMode = XhttpPolicy.DefaultMode;
    private string _security = "tls";
    private string _sni = "";
    private string _fingerprint = "";
    private string _alpn = "";
    private string _realityPublicKey = "";
    private string _realityShortId = "";
    private string _ech = "";
    private string _encryption = "none";
    private string _flow = "";
    private string _xPaddingBytes = "";
    private string _xPaddingObfsMode = "unset";
    private string _xPaddingKey = "";
    private string _xPaddingHeader = "";
    private string _xPaddingPlacement = "";
    private string _xPaddingMethod = "";
    private string _uplinkHttpMethod = "";
    private string _sessionIdPlacement = "";
    private string _sessionIdKey = "";
    private string _sessionIdTable = "";
    private string _sessionIdLength = "";
    private string _seqPlacement = "";
    private string _seqKey = "";
    private string _uplinkDataPlacement = "";
    private string _uplinkDataKey = "";
    private string _uplinkChunkSize = "";
    private string _noGrpcHeader = "unset";
    private string _scMaxEachPostBytes = "";
    private string _scMinPostsIntervalMs = "";
    private string _maxConcurrency = "";
    private string _maxConnections = "";
    private string _cMaxReuseTimes = "";
    private string _hMaxRequestTimes = "";
    private string _hMaxReusableSecs = "";
    private string _hKeepAlivePeriod = "";

    public ProfileEditorDraft()
    {
        FingerprintChoices.Add(Option("", "не задан"));
        foreach (var fingerprint in KnownFingerprints)
            FingerprintChoices.Add(Option(fingerprint, fingerprint));
        FlowChoices.Add(Option("", "не задан"));
        FlowChoices.Add(Option(VisionFlow, VisionFlow));
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public ObservableCollection<ProfileEditorOption> FingerprintChoices { get; } = [];
    public ObservableCollection<ProfileEditorOption> FlowChoices { get; } = [];
    public ObservableCollection<ProfileEditorEntry> Headers { get; } = [];
    public ObservableCollection<ProfileEditorEntry> ExtraParameters { get; } = [];

    public bool ShowWs => _transport == "ws";
    public bool ShowGrpc => _transport == "grpc";
    public bool ShowXhttp => XhttpPolicy.IsXhttp(_transport);
    public bool ShowReality => _security == "reality";
    public bool ShowEch => _security == "tls";
    public bool ShowFlow => _transport == "tcp" && _security is "tls" or "reality";

    public string Name { get => _name; set => Set(ref _name, value ?? ""); }
    public string LinkText { get => _linkText; set => Set(ref _linkText, value ?? ""); }
    public string Host { get => _host; set => Set(ref _host, value ?? ""); }
    public string Port { get => _port; set => Set(ref _port, value ?? ""); }
    public string Uuid { get => _uuid; set => Set(ref _uuid, value ?? ""); }
    public OutboundEngine Engine { get => _engine; set => Set(ref _engine, value); }

    public string Transport
    {
        get => _transport;
        set
        {
            var normalized = XhttpPolicy.NormalizeTransport(NormalizeToken(value, "tcp"));
            if (!Set(ref _transport, normalized))
                return;
            NotifyVisibility();
        }
    }

    public string WsPath { get => _wsPath; set => Set(ref _wsPath, value ?? ""); }
    public string WsHost { get => _wsHost; set => Set(ref _wsHost, value ?? ""); }
    public string GrpcServiceName { get => _grpcServiceName; set => Set(ref _grpcServiceName, value ?? ""); }
    public string XhttpPath { get => _xhttpPath; set => Set(ref _xhttpPath, value ?? ""); }
    public string XhttpHost { get => _xhttpHost; set => Set(ref _xhttpHost, value ?? ""); }
    public XhttpMode XhttpMode { get => _xhttpMode; set => Set(ref _xhttpMode, value); }

    public string Security
    {
        get => _security;
        set
        {
            if (!Set(ref _security, NormalizeToken(value, "tls")))
                return;
            NotifyVisibility();
        }
    }

    public string Sni { get => _sni; set => Set(ref _sni, value ?? ""); }

    public string Fingerprint
    {
        get => _fingerprint;
        set => AssignChoice(ref _fingerprint, value, FingerprintChoices, nameof(Fingerprint));
    }

    public string Alpn { get => _alpn; set => Set(ref _alpn, value ?? ""); }
    public string RealityPublicKey { get => _realityPublicKey; set => Set(ref _realityPublicKey, value ?? ""); }
    public string RealityShortId { get => _realityShortId; set => Set(ref _realityShortId, value ?? ""); }
    public string Ech { get => _ech; set => Set(ref _ech, value?.Trim() ?? ""); }

    public string Encryption
    {
        get => _encryption;
        set => Set(ref _encryption, string.IsNullOrWhiteSpace(value) ? "none" : value.Trim());
    }

    public string Flow
    {
        get => _flow;
        set => AssignChoice(ref _flow, value, FlowChoices, nameof(Flow));
    }

    public string XPaddingBytes { get => _xPaddingBytes; set => Set(ref _xPaddingBytes, value ?? ""); }
    public string XPaddingObfsMode { get => _xPaddingObfsMode; set => Set(ref _xPaddingObfsMode, value ?? ""); }
    public string XPaddingKey { get => _xPaddingKey; set => Set(ref _xPaddingKey, value ?? ""); }
    public string XPaddingHeader { get => _xPaddingHeader; set => Set(ref _xPaddingHeader, value ?? ""); }
    public string XPaddingPlacement { get => _xPaddingPlacement; set => Set(ref _xPaddingPlacement, value ?? ""); }
    public string XPaddingMethod { get => _xPaddingMethod; set => Set(ref _xPaddingMethod, value ?? ""); }
    public string UplinkHttpMethod { get => _uplinkHttpMethod; set => Set(ref _uplinkHttpMethod, value ?? ""); }
    public string SessionIdPlacement { get => _sessionIdPlacement; set => Set(ref _sessionIdPlacement, value ?? ""); }
    public string SessionIdKey { get => _sessionIdKey; set => Set(ref _sessionIdKey, value ?? ""); }
    public string SessionIdTable { get => _sessionIdTable; set => Set(ref _sessionIdTable, value ?? ""); }
    public string SessionIdLength { get => _sessionIdLength; set => Set(ref _sessionIdLength, value ?? ""); }
    public string SeqPlacement { get => _seqPlacement; set => Set(ref _seqPlacement, value ?? ""); }
    public string SeqKey { get => _seqKey; set => Set(ref _seqKey, value ?? ""); }
    public string UplinkDataPlacement { get => _uplinkDataPlacement; set => Set(ref _uplinkDataPlacement, value ?? ""); }
    public string UplinkDataKey { get => _uplinkDataKey; set => Set(ref _uplinkDataKey, value ?? ""); }
    public string UplinkChunkSize { get => _uplinkChunkSize; set => Set(ref _uplinkChunkSize, value ?? ""); }
    public string NoGrpcHeader { get => _noGrpcHeader; set => Set(ref _noGrpcHeader, value ?? ""); }
    public string ScMaxEachPostBytes { get => _scMaxEachPostBytes; set => Set(ref _scMaxEachPostBytes, value ?? ""); }
    public string ScMinPostsIntervalMs { get => _scMinPostsIntervalMs; set => Set(ref _scMinPostsIntervalMs, value ?? ""); }
    public string MaxConcurrency { get => _maxConcurrency; set => Set(ref _maxConcurrency, value ?? ""); }
    public string MaxConnections { get => _maxConnections; set => Set(ref _maxConnections, value ?? ""); }
    public string CMaxReuseTimes { get => _cMaxReuseTimes; set => Set(ref _cMaxReuseTimes, value ?? ""); }
    public string HMaxRequestTimes { get => _hMaxRequestTimes; set => Set(ref _hMaxRequestTimes, value ?? ""); }
    public string HMaxReusableSecs { get => _hMaxReusableSecs; set => Set(ref _hMaxReusableSecs, value ?? ""); }
    public string HKeepAlivePeriod { get => _hKeepAlivePeriod; set => Set(ref _hKeepAlivePeriod, value ?? ""); }

    public void Load(VpnProfile profile)
    {
        ArgumentNullException.ThrowIfNull(profile);
        CopyFrom(profile, replaceName: true, replaceEngine: true);
        try
        {
            LinkText = VlessLinkFormatter.Build(profile);
        }
        catch (ArgumentException)
        {
            // Ссылку не пишем в журнал: в ней UUID и ключи. Пустое поле не мешает открыть окно.
            LinkText = "";
        }
    }

    /// <summary>
    /// Подставляет разобранную ссылку. Уже введённое название не затирается фрагментом.
    /// Движок ссылка не содержит и здесь не меняется.
    /// </summary>
    public void ApplyParsed(VpnProfile profile)
    {
        ArgumentNullException.ThrowIfNull(profile);
        CopyFrom(profile, replaceName: string.IsNullOrWhiteSpace(Name), replaceEngine: false);
    }

    public VpnProfile ToProfile()
    {
        if (!int.TryParse(Port.Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var port))
            throw new ArgumentException("Некорректный порт.");

        var profile = new VpnProfile
        {
            Name = Name.Trim(),
            Uuid = Uuid.Trim(),
            Host = Host.Trim(),
            Port = port,
            Engine = Engine,
            Type = Transport,
            Security = Security,
            Encryption = string.IsNullOrWhiteSpace(Encryption) ? "none" : Encryption.Trim(),
            Sni = EmptyToNull(Sni),
            Fingerprint = EmptyToNull(Fingerprint),
            Alpn = ParseAlpn(Alpn),
            Flow = ShowFlow ? EmptyToNull(Flow) : null
        };

        if (ShowReality)
        {
            profile.RealityPublicKey = EmptyToNull(RealityPublicKey);
            profile.RealityShortId = EmptyToNull(RealityShortId);
        }

        switch (Transport)
        {
            case "ws":
                profile.WsPath = EmptyToNull(WsPath);
                profile.WsHost = EmptyToNull(WsHost);
                break;
            case "grpc":
                profile.GrpcServiceName = EmptyToNull(GrpcServiceName);
                break;
            case "xhttp":
                profile.XhttpPath = EmptyToNull(XhttpPath);
                profile.XhttpHost = EmptyToNull(XhttpHost);
                profile.XhttpMode = XhttpMode;
                profile.XhttpExtra = BuildXhttpExtra();
                break;
        }

        foreach (var entry in ExtraParameters)
        {
            var key = entry.Key.Trim();
            if (key.Length == 0 || key.Equals("ech", StringComparison.OrdinalIgnoreCase))
                continue;
            profile.ExtraQuery[key] = entry.Value ?? "";
        }

        // ECH живёт в extraQuery и пишется только при security=tls.
        if (ShowEch && EmptyToNull(Ech) is { } ech)
            profile.ExtraQuery["ech"] = ech;

        return profile;
    }

    public string BuildLink() => VlessLinkFormatter.Build(ToProfile());

    public void AddHeader() => Headers.Add(new ProfileEditorEntry());
    public void RemoveHeader(ProfileEditorEntry entry) => Headers.Remove(entry);
    public void AddExtraParameter() => ExtraParameters.Add(new ProfileEditorEntry());
    public void RemoveExtraParameter(ProfileEditorEntry entry) => ExtraParameters.Remove(entry);

    private void CopyFrom(VpnProfile source, bool replaceName, bool replaceEngine)
    {
        if (replaceName)
            Name = source.Name ?? "";
        if (replaceEngine)
            Engine = source.Engine;

        Uuid = source.Uuid ?? "";
        Host = source.Host ?? "";
        Port = source.Port.ToString(CultureInfo.InvariantCulture);
        Transport = string.IsNullOrWhiteSpace(source.Type) ? "tcp" : source.Type;
        Security = string.IsNullOrWhiteSpace(source.Security) ? "tls" : source.Security;
        Encryption = string.IsNullOrWhiteSpace(source.Encryption) ? "none" : source.Encryption;
        Sni = source.Sni ?? "";
        Fingerprint = source.Fingerprint ?? "";
        Alpn = source.Alpn is { Count: > 0 } ? string.Join(",", source.Alpn) : "";
        Flow = source.Flow ?? "";
        RealityPublicKey = source.RealityPublicKey ?? "";
        RealityShortId = source.RealityShortId ?? "";
        WsPath = source.WsPath ?? "";
        WsHost = source.WsHost ?? "";
        GrpcServiceName = source.GrpcServiceName ?? "";
        XhttpPath = source.XhttpPath ?? "";
        XhttpHost = source.XhttpHost ?? "";
        XhttpMode = source.XhttpMode;
        Ech = VlessProfileSecurity.Ech(source) ?? "";
        CopyXhttp(source.XhttpExtra);
        ReplaceEntries(ExtraParameters, source.ExtraQuery, skipEch: true);
    }

    private void CopyXhttp(XhttpExtraModel? extra)
    {
        ReplaceEntries(Headers, extra?.Headers, skipEch: false);
        XPaddingBytes = extra?.XPaddingBytes ?? "";
        XPaddingObfsMode = FormatBool(extra?.XPaddingObfsMode);
        XPaddingKey = extra?.XPaddingKey ?? "";
        XPaddingHeader = extra?.XPaddingHeader ?? "";
        XPaddingPlacement = extra?.XPaddingPlacement ?? "";
        XPaddingMethod = extra?.XPaddingMethod ?? "";
        UplinkHttpMethod = extra?.UplinkHttpMethod ?? "";
        SessionIdPlacement = extra?.SessionIdPlacement ?? "";
        SessionIdKey = extra?.SessionIdKey ?? "";
        SessionIdTable = extra?.SessionIdTable ?? "";
        SessionIdLength = extra?.SessionIdLength ?? "";
        SeqPlacement = extra?.SeqPlacement ?? "";
        SeqKey = extra?.SeqKey ?? "";
        UplinkDataPlacement = extra?.UplinkDataPlacement ?? "";
        UplinkDataKey = extra?.UplinkDataKey ?? "";
        UplinkChunkSize = extra?.UplinkChunkSize ?? "";
        NoGrpcHeader = FormatBool(extra?.NoGrpcHeader);
        ScMaxEachPostBytes = extra?.ScMaxEachPostBytes ?? "";
        ScMinPostsIntervalMs = extra?.ScMinPostsIntervalMs ?? "";
        var xmux = extra?.Xmux;
        MaxConcurrency = xmux?.MaxConcurrency ?? "";
        MaxConnections = xmux?.MaxConnections ?? "";
        CMaxReuseTimes = xmux?.CMaxReuseTimes ?? "";
        HMaxRequestTimes = xmux?.HMaxRequestTimes ?? "";
        HMaxReusableSecs = xmux?.HMaxReusableSecs ?? "";
        HKeepAlivePeriod = xmux?.HKeepAlivePeriod?.ToString(CultureInfo.InvariantCulture) ?? "";
    }

    private XhttpExtraModel? BuildXhttpExtra()
    {
        var headers = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var entry in Headers)
        {
            var name = entry.Key.Trim();
            if (name.Length == 0)
                continue;
            headers[name] = entry.Value ?? "";
        }

        var extra = new XhttpExtraModel
        {
            Headers = headers.Count == 0 ? null : headers,
            XPaddingBytes = EmptyToNull(XPaddingBytes),
            XPaddingObfsMode = ParseOptionalBool(XPaddingObfsMode),
            XPaddingKey = EmptyToNull(XPaddingKey),
            XPaddingHeader = EmptyToNull(XPaddingHeader),
            XPaddingPlacement = EmptyToNull(XPaddingPlacement),
            XPaddingMethod = EmptyToNull(XPaddingMethod),
            UplinkHttpMethod = EmptyToNull(UplinkHttpMethod),
            SessionIdPlacement = EmptyToNull(SessionIdPlacement),
            SessionIdKey = EmptyToNull(SessionIdKey),
            SessionIdTable = EmptyToNull(SessionIdTable),
            SessionIdLength = EmptyToNull(SessionIdLength),
            SeqPlacement = EmptyToNull(SeqPlacement),
            SeqKey = EmptyToNull(SeqKey),
            UplinkDataPlacement = EmptyToNull(UplinkDataPlacement),
            UplinkDataKey = EmptyToNull(UplinkDataKey),
            UplinkChunkSize = EmptyToNull(UplinkChunkSize),
            NoGrpcHeader = ParseOptionalBool(NoGrpcHeader),
            ScMaxEachPostBytes = EmptyToNull(ScMaxEachPostBytes),
            ScMinPostsIntervalMs = EmptyToNull(ScMinPostsIntervalMs),
            Xmux = BuildXmux()
        };

        if (extra.Headers is null
            && extra.XPaddingBytes is null
            && extra.XPaddingObfsMode is null
            && extra.XPaddingKey is null
            && extra.XPaddingHeader is null
            && extra.XPaddingPlacement is null
            && extra.XPaddingMethod is null
            && extra.UplinkHttpMethod is null
            && extra.SessionIdPlacement is null
            && extra.SessionIdKey is null
            && extra.SessionIdTable is null
            && extra.SessionIdLength is null
            && extra.SeqPlacement is null
            && extra.SeqKey is null
            && extra.UplinkDataPlacement is null
            && extra.UplinkDataKey is null
            && extra.UplinkChunkSize is null
            && extra.NoGrpcHeader is null
            && extra.ScMaxEachPostBytes is null
            && extra.ScMinPostsIntervalMs is null
            && extra.Xmux is null)
            return null;

        return extra;
    }

    private XmuxModel? BuildXmux()
    {
        var xmux = new XmuxModel
        {
            MaxConcurrency = EmptyToNull(MaxConcurrency),
            MaxConnections = EmptyToNull(MaxConnections),
            CMaxReuseTimes = EmptyToNull(CMaxReuseTimes),
            HMaxRequestTimes = EmptyToNull(HMaxRequestTimes),
            HMaxReusableSecs = EmptyToNull(HMaxReusableSecs),
            HKeepAlivePeriod = ParseKeepAlive(HKeepAlivePeriod)
        };
        if (xmux.MaxConcurrency is null
            && xmux.MaxConnections is null
            && xmux.CMaxReuseTimes is null
            && xmux.HMaxRequestTimes is null
            && xmux.HMaxReusableSecs is null
            && xmux.HKeepAlivePeriod is null)
            return null;
        return xmux;
    }

    private void AssignChoice(ref string field, string? value, ObservableCollection<ProfileEditorOption> choices, string propertyName)
    {
        var next = value?.Trim() ?? "";
        if (field == next)
            return;
        EnsureChoice(choices, next);
        field = next;
        OnPropertyChanged(propertyName);
    }

    private static void EnsureChoice(ObservableCollection<ProfileEditorOption> choices, string value)
    {
        if (value.Length == 0 || choices.Any(option => string.Equals(option.Value, value, StringComparison.Ordinal)))
            return;
        choices.Add(Option(value, value));
    }

    private static void ReplaceEntries(
        ObservableCollection<ProfileEditorEntry> target,
        IEnumerable<KeyValuePair<string, string>>? source,
        bool skipEch)
    {
        target.Clear();
        if (source is null)
            return;
        foreach (var pair in source)
        {
            if (string.IsNullOrWhiteSpace(pair.Key))
                continue;
            if (skipEch && pair.Key.Equals("ech", StringComparison.OrdinalIgnoreCase))
                continue;
            target.Add(new ProfileEditorEntry(pair.Key, pair.Value ?? ""));
        }
    }

    private void NotifyVisibility() => OnPropertiesChanged(
        nameof(ShowWs), nameof(ShowGrpc), nameof(ShowXhttp), nameof(ShowReality), nameof(ShowEch), nameof(ShowFlow));

    private static string NormalizeToken(string? value, string fallback)
    {
        if (string.IsNullOrWhiteSpace(value))
            return fallback;
        return value.Trim().ToLowerInvariant();
    }

    private static string? EmptyToNull(string? value)
    {
        var trimmed = value?.Trim();
        return string.IsNullOrEmpty(trimmed) ? null : trimmed;
    }

    private static List<string> ParseAlpn(string text)
    {
        if (string.IsNullOrWhiteSpace(text))
            return [];
        return text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).ToList();
    }

    private static bool? ParseOptionalBool(string value) => value.Trim() switch
    {
        "true" => true,
        "false" => false,
        "" or "unset" => null,
        _ => throw new ArgumentException("Недопустимое значение логического поля XHTTP.")
    };

    private static string FormatBool(bool? value) => value switch
    {
        true => "true",
        false => "false",
        _ => "unset"
    };

    private static long? ParseKeepAlive(string text)
    {
        if (string.IsNullOrWhiteSpace(text))
            return null;
        if (!long.TryParse(text.Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var period))
            throw new ArgumentException("XHTTP: hKeepAlivePeriod должно быть целым числом секунд.");
        return period;
    }

    private static ProfileEditorOption Option(string value, string label) => new(value, label);

    private bool Set<T>(ref T field, T value, [CallerMemberName] string? propertyName = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value))
            return false;
        field = value;
        OnPropertyChanged(propertyName);
        return true;
    }

    private void OnPropertyChanged(string? propertyName) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));

    private void OnPropertiesChanged(params string[] propertyNames)
    {
        foreach (var propertyName in propertyNames)
            OnPropertyChanged(propertyName);
    }
}

public sealed class ProfileEditorOption
{
    public ProfileEditorOption(string value, string label)
    {
        Value = value;
        Label = label;
    }

    public string Value { get; }
    public string Label { get; }
}

public sealed class ProfileEditorEntry : INotifyPropertyChanged
{
    private string _key;
    private string _value;

    public ProfileEditorEntry()
        : this("", "")
    {
    }

    public ProfileEditorEntry(string key, string value)
    {
        _key = key ?? "";
        _value = value ?? "";
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public string Key
    {
        get => _key;
        set
        {
            var next = value ?? "";
            if (_key == next)
                return;
            _key = next;
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Key)));
        }
    }

    public string Value
    {
        get => _value;
        set
        {
            var next = value ?? "";
            if (_value == next)
                return;
            _value = next;
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Value)));
        }
    }
}
