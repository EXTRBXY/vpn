using NothingVpn.Application.Models;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Domain.Policies;
using NothingVpn.Infrastructure.Profile;
using NothingVpn.Presentation;

namespace NothingVpn.Application.Tests;

public sealed class ProfileEditorDraftTests
{
    private const string Uuid = "11111111-2222-3333-4444-555555555555";
    private const string Host = "node.example.com";
    private const string AcceptableEch = "AEH+DQA9AAAgACABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fIAAEAAEAASAOcHVibGljLmV4YW1wbGUAAA==";

    private static string Encryption =>
        "mlkem768x25519plus.native.0rtt." + Convert.ToBase64String(Enumerable.Range(1, 32).Select(i => (byte)i).ToArray())
            .TrimEnd('=').Replace('+', '-').Replace('/', '_');

    [Fact]
    public void Defaults_UseAutoEngineAndTcpTls()
    {
        var draft = new ProfileEditorDraft();

        Assert.Equal(OutboundEnginePolicy.DefaultPreference, draft.Engine);
        Assert.Equal("tcp", draft.Transport);
        Assert.Equal("tls", draft.Security);
        Assert.Equal("none", draft.Encryption);
        Assert.True(draft.ShowFlow);
        Assert.True(draft.ShowEch);
        Assert.False(draft.ShowWs);
        Assert.False(draft.ShowGrpc);
        Assert.False(draft.ShowXhttp);
        Assert.False(draft.ShowReality);
        Assert.Contains(draft.FingerprintChoices, option => option.Value == "" && option.Label == "не задан");
        Assert.Contains(draft.FingerprintChoices, option => option.Value == "chrome");
    }

    [Fact]
    public void Roundtrip_TcpTls_PreservesSecurityFlowEncryptionAndEch()
    {
        var draft = BaseDraft();
        draft.Sni = "www.example.org";
        draft.Fingerprint = "chrome";
        draft.Alpn = "h2,http/1.1";
        draft.Flow = "xtls-rprx-vision";
        draft.Encryption = Encryption;
        draft.Ech = AcceptableEch;
        draft.WsPath = "/foreign";
        draft.GrpcServiceName = "foreign";
        draft.XhttpPath = "/foreign";
        draft.RealityPublicKey = "key";
        draft.RealityShortId = "a1";

        var built = draft.ToProfile();
        Assert.Null(built.WsPath);
        Assert.Null(built.GrpcServiceName);
        Assert.Null(built.XhttpPath);
        Assert.Null(built.RealityPublicKey);
        Assert.Null(built.RealityShortId);
        Assert.Equal("xtls-rprx-vision", built.Flow);
        Assert.Equal(AcceptableEch, built.ExtraQuery["ech"]);

        AssertSame(built, Parse(draft));
    }

    [Fact]
    public void Roundtrip_Reality()
    {
        var draft = BaseDraft();
        draft.Security = "reality";
        draft.Sni = "www.example.org";
        draft.Fingerprint = "firefox";
        draft.RealityPublicKey = "key";
        draft.RealityShortId = "a1";
        draft.Flow = "xtls-rprx-vision";
        draft.Ech = AcceptableEch;

        var built = draft.ToProfile();
        Assert.False(built.ExtraQuery.ContainsKey("ech"));
        Assert.Equal("key", built.RealityPublicKey);
        Assert.Equal("a1", built.RealityShortId);
        AssertSame(built, Parse(draft));
        Assert.DoesNotContain("ech=", draft.BuildLink(), StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void Roundtrip_WebSocket_OmitsOtherTransportsAndFlow()
    {
        var draft = BaseDraft();
        draft.Transport = "ws";
        draft.WsPath = "/ws";
        draft.WsHost = "cdn.example.org";
        draft.GrpcServiceName = "svc";
        draft.XhttpPath = "/xh";
        draft.XhttpHost = "xh.example.org";
        draft.Flow = "xtls-rprx-vision";
        draft.MaxConcurrency = "8-16";

        var built = draft.ToProfile();
        Assert.Equal("/ws", built.WsPath);
        Assert.Equal("cdn.example.org", built.WsHost);
        Assert.Null(built.GrpcServiceName);
        Assert.Null(built.XhttpPath);
        Assert.Null(built.XhttpExtra);
        Assert.Null(built.Flow);

        var link = draft.BuildLink();
        Assert.DoesNotContain("serviceName=", link, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("flow=", link, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("xmux", link, StringComparison.OrdinalIgnoreCase);
        AssertSame(built, VlessLinkParser.Parse(link));
    }

    [Fact]
    public void Roundtrip_Grpc_OmitsFlowAndOtherTransports()
    {
        var draft = BaseDraft();
        draft.Transport = "grpc";
        draft.GrpcServiceName = "GunService";
        draft.WsPath = "/ws";
        draft.Flow = "custom-flow";

        var built = draft.ToProfile();
        Assert.Equal("GunService", built.GrpcServiceName);
        Assert.Null(built.WsPath);
        Assert.Null(built.Flow);
        AssertSame(built, Parse(draft));
    }

    [Fact]
    public void Roundtrip_Xhttp_PreservesExtraAndOwnXmux()
    {
        var draft = BaseDraft();
        draft.Transport = "xhttp";
        draft.Security = "tls";
        draft.XhttpPath = "/xh";
        draft.XhttpHost = "cdn.example.org";
        draft.XhttpMode = XhttpMode.StreamUp;
        draft.Flow = "xtls-rprx-vision";
        draft.WsPath = "/ws";
        draft.Headers.Add(new ProfileEditorEntry("User-Agent", "ua"));
        draft.XPaddingBytes = "100-1000";
        draft.XPaddingObfsMode = "true";
        draft.XPaddingKey = "pad";
        draft.UplinkHttpMethod = "POST";
        draft.SessionIdLength = "16";
        draft.UplinkChunkSize = "200-400";
        draft.NoGrpcHeader = "true";
        draft.ScMaxEachPostBytes = "1000000";
        draft.ScMinPostsIntervalMs = "30-50";
        draft.MaxConcurrency = "8-16";
        draft.HMaxRequestTimes = "600-900";
        draft.HKeepAlivePeriod = "-1";

        var built = draft.ToProfile();
        Assert.Null(built.Flow);
        Assert.Null(built.WsPath);
        Assert.NotNull(built.XhttpExtra);
        Assert.Equal("8-16", built.XhttpExtra!.Xmux!.MaxConcurrency);
        Assert.Null(built.XhttpExtra.Xmux.MaxConnections);
        Assert.Equal(-1, built.XhttpExtra.Xmux.HKeepAlivePeriod);

        var parsed = Parse(draft);
        AssertSame(built, parsed);
        Assert.Equal(XhttpMode.StreamUp, parsed.XhttpMode);
        Assert.DoesNotContain("flow=", draft.BuildLink(), StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void ToProfile_OmitsEmptyXmux()
    {
        var draft = BaseDraft();
        draft.Transport = "xhttp";
        draft.XPaddingBytes = "100-1000";
        draft.MaxConcurrency = "  ";
        draft.HKeepAlivePeriod = "";

        var built = draft.ToProfile();
        Assert.NotNull(built.XhttpExtra);
        Assert.Null(built.XhttpExtra!.Xmux);
        Assert.Equal("100-1000", built.XhttpExtra.XPaddingBytes);
        Assert.DoesNotContain("xmux", draft.BuildLink(), StringComparison.OrdinalIgnoreCase);

        draft.XPaddingBytes = "";
        Assert.Null(draft.ToProfile().XhttpExtra);
    }

    [Fact]
    public void ExtraQuery_PreservesUnknownAndDoesNotDuplicateEch()
    {
        var draft = BaseDraft();
        draft.Ech = AcceptableEch;
        draft.ExtraParameters.Add(new ProfileEditorEntry("ech", "other"));
        draft.ExtraParameters.Add(new ProfileEditorEntry("spx", "1"));
        draft.ExtraParameters.Add(new ProfileEditorEntry("  ", "ignored"));

        var built = draft.ToProfile();
        Assert.Equal(AcceptableEch, built.ExtraQuery["ech"]);
        Assert.Equal("1", built.ExtraQuery["spx"]);
        Assert.Equal(2, built.ExtraQuery.Count);

        var reloaded = new ProfileEditorDraft();
        reloaded.Load(Parse(draft));
        Assert.Equal(AcceptableEch, reloaded.Ech);
        Assert.DoesNotContain(reloaded.ExtraParameters, entry => entry.Key.Equals("ech", StringComparison.OrdinalIgnoreCase));
        Assert.Contains(reloaded.ExtraParameters, entry => entry.Key == "spx" && entry.Value == "1");
    }

    [Fact]
    public void Reality_WithoutPublicKeyShortIdOrSni_IsRejectedByParser()
    {
        var draft = BaseDraft();
        draft.Security = "reality";
        draft.Sni = "";
        draft.RealityPublicKey = "";
        draft.RealityShortId = "";

        var error = Assert.Throws<ArgumentException>(() => VlessLinkParser.Parse(draft.BuildLink()));
        Assert.Contains("Reality", error.Message, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void Xmux_InvalidRange_IsRejectedByParser()
    {
        var draft = BaseDraft();
        draft.Transport = "xhttp";
        draft.MaxConcurrency = "9-1";

        var error = Assert.Throws<ArgumentException>(() => VlessLinkParser.Parse(draft.BuildLink()));
        Assert.Contains("maxConcurrency", error.Message, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void ApplyParsed_KeepsEnteredNameAndEngine()
    {
        var draft = BaseDraft();
        draft.Name = "Своё";
        draft.Engine = OutboundEngine.SingBox;
        var parsed = VlessLinkParser.Parse(
            $"vless://{Uuid}@other.example.com:8443?type=ws&security=tls&path=%2Fws#Другое");

        draft.ApplyParsed(parsed);

        Assert.Equal("Своё", draft.Name);
        Assert.Equal(OutboundEngine.SingBox, draft.Engine);
        Assert.Equal("other.example.com", draft.Host);
        Assert.Equal("8443", draft.Port);
        Assert.Equal("ws", draft.Transport);
        Assert.Equal("/ws", draft.WsPath);
        Assert.True(draft.ShowWs);
        Assert.False(draft.ShowFlow);

        draft.Name = " ";
        draft.ApplyParsed(parsed);
        Assert.Equal("Другое", draft.Name);
        Assert.Equal(OutboundEngine.SingBox, draft.Engine);
    }

    [Fact]
    public void Load_KeepsUnknownFingerprintCustomFlowAndEngine()
    {
        var profile = VlessLinkParser.Parse(
            $"vless://{Uuid}@{Host}:443?type=tcp&security=tls&fp=chrome&flow=xtls-rprx-vision#Node");
        profile.Fingerprint = "custom-fp";
        profile.Flow = "custom-flow";
        profile.Engine = OutboundEngine.Xray;

        var draft = new ProfileEditorDraft();
        draft.Load(profile);

        Assert.Equal(VlessLinkFormatter.Build(profile), draft.LinkText);
        Assert.Equal(OutboundEngine.Xray, draft.Engine);
        Assert.Equal("custom-fp", draft.Fingerprint);
        Assert.Equal("custom-flow", draft.Flow);
        Assert.Contains(draft.FingerprintChoices, option => option.Value == "custom-fp");
        Assert.Contains(draft.FlowChoices, option => option.Value == "custom-flow");
        Assert.Contains(draft.FlowChoices, option => option.Value == "xtls-rprx-vision");
        Assert.Equal("custom-flow", draft.ToProfile().Flow);

        draft.Transport = "ws";
        Assert.False(draft.ShowFlow);
        Assert.Null(draft.ToProfile().Flow);
        draft.Transport = "tcp";
        Assert.True(draft.ShowFlow);
        Assert.Equal("custom-flow", draft.ToProfile().Flow);
    }

    [Fact]
    public void Visibility_FollowsTransportAndSecurity()
    {
        var draft = new ProfileEditorDraft();
        draft.Security = "reality";
        Assert.True(draft.ShowReality);
        Assert.False(draft.ShowEch);
        Assert.True(draft.ShowFlow);

        draft.Transport = "ws";
        Assert.True(draft.ShowWs);
        Assert.False(draft.ShowFlow);

        draft.Transport = "grpc";
        Assert.True(draft.ShowGrpc);
        Assert.False(draft.ShowWs);
        Assert.False(draft.ShowXhttp);

        draft.Transport = "xhttp";
        Assert.True(draft.ShowXhttp);
        Assert.False(draft.ShowFlow);

        draft.Transport = "tcp";
        draft.Security = "none";
        Assert.False(draft.ShowFlow);
        Assert.False(draft.ShowEch);
        Assert.False(draft.ShowReality);
    }

    private static ProfileEditorDraft BaseDraft() => new()
    {
        Name = "Node",
        Uuid = Uuid,
        Host = Host,
        Port = "443"
    };

    private static VpnProfile Parse(ProfileEditorDraft draft) => VlessLinkParser.Parse(draft.BuildLink());

    private static void AssertSame(VpnProfile built, VpnProfile parsed)
    {
        Assert.Equal(built.Uuid, parsed.Uuid, ignoreCase: true);
        Assert.Equal(built.Host, parsed.Host, ignoreCase: true);
        Assert.Equal(built.Port, parsed.Port);
        Assert.Equal(built.Name, parsed.Name);
        Assert.Equal(built.Type, parsed.Type);
        Assert.Equal(built.Security, parsed.Security);
        Assert.Equal(built.Encryption, parsed.Encryption);
        Assert.Equal(built.Sni, parsed.Sni);
        Assert.Equal(built.Fingerprint, parsed.Fingerprint);
        Assert.Equal(built.Alpn, parsed.Alpn);
        Assert.Equal(built.Flow, parsed.Flow);
        Assert.Equal(built.RealityPublicKey, parsed.RealityPublicKey);
        Assert.Equal(built.RealityShortId, parsed.RealityShortId);
        Assert.Equal(built.WsPath, parsed.WsPath);
        Assert.Equal(built.WsHost, parsed.WsHost);
        Assert.Equal(built.GrpcServiceName, parsed.GrpcServiceName);
        Assert.Equal(built.XhttpPath, parsed.XhttpPath);
        Assert.Equal(built.XhttpHost, parsed.XhttpHost);
        Assert.Equal(built.XhttpMode, parsed.XhttpMode);
        Assert.Equal(built.ExtraQuery, parsed.ExtraQuery);
        AssertExtra(built.XhttpExtra, parsed.XhttpExtra);
    }

    private static void AssertExtra(XhttpExtraModel? built, XhttpExtraModel? parsed)
    {
        if (built is null)
        {
            Assert.Null(parsed);
            return;
        }

        Assert.NotNull(parsed);
        Assert.Equal(built.Headers, parsed!.Headers);
        Assert.Equal(built.XPaddingBytes, parsed.XPaddingBytes);
        Assert.Equal(built.XPaddingObfsMode, parsed.XPaddingObfsMode);
        Assert.Equal(built.XPaddingKey, parsed.XPaddingKey);
        Assert.Equal(built.XPaddingHeader, parsed.XPaddingHeader);
        Assert.Equal(built.XPaddingPlacement, parsed.XPaddingPlacement);
        Assert.Equal(built.XPaddingMethod, parsed.XPaddingMethod);
        Assert.Equal(built.UplinkHttpMethod, parsed.UplinkHttpMethod);
        Assert.Equal(built.SessionIdPlacement, parsed.SessionIdPlacement);
        Assert.Equal(built.SessionIdKey, parsed.SessionIdKey);
        Assert.Equal(built.SessionIdTable, parsed.SessionIdTable);
        Assert.Equal(built.SessionIdLength, parsed.SessionIdLength);
        Assert.Equal(built.SeqPlacement, parsed.SeqPlacement);
        Assert.Equal(built.SeqKey, parsed.SeqKey);
        Assert.Equal(built.UplinkDataPlacement, parsed.UplinkDataPlacement);
        Assert.Equal(built.UplinkDataKey, parsed.UplinkDataKey);
        Assert.Equal(built.UplinkChunkSize, parsed.UplinkChunkSize);
        Assert.Equal(built.NoGrpcHeader, parsed.NoGrpcHeader);
        Assert.Equal(built.ScMaxEachPostBytes, parsed.ScMaxEachPostBytes);
        Assert.Equal(built.ScMinPostsIntervalMs, parsed.ScMinPostsIntervalMs);
        if (built.Xmux is null)
        {
            Assert.Null(parsed.Xmux);
            return;
        }

        Assert.NotNull(parsed.Xmux);
        Assert.Equal(built.Xmux.MaxConcurrency, parsed.Xmux!.MaxConcurrency);
        Assert.Equal(built.Xmux.MaxConnections, parsed.Xmux.MaxConnections);
        Assert.Equal(built.Xmux.CMaxReuseTimes, parsed.Xmux.CMaxReuseTimes);
        Assert.Equal(built.Xmux.HMaxRequestTimes, parsed.Xmux.HMaxRequestTimes);
        Assert.Equal(built.Xmux.HMaxReusableSecs, parsed.Xmux.HMaxReusableSecs);
        Assert.Equal(built.Xmux.HKeepAlivePeriod, parsed.Xmux.HKeepAlivePeriod);
    }
}
