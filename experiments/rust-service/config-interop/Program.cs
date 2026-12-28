// Сравнение фактических генераторов .NET и Rust. Все данные вымышлены.
// Структурное сравнение JSON: порядок свойств не значим, порядок массивов значим.
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using NothingVpn.Application.Engine;
using NothingVpn.Application.Models;
using NothingVpn.Application.Ports;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Domain.Policies;
using NothingVpn.Infrastructure.Ports;
using NothingVpn.Infrastructure.RuleSets;
using NothingVpn.Infrastructure.ServiceHost;
using NothingVpn.Infrastructure.SingBox;
using NothingVpn.Infrastructure.Store;
using NothingVpn.Infrastructure.Xray;

const string DomainList = "U1JTAnjaYmRgYmBkAIMGCCNr1apV/Kk5BbmJFal6JcmpRZkpXP8ZAAEAAP//flwJmw==";
const string IpList = "U1JTAnjaYmRgY2SAACaW0wyFDCDiv4ACI+8OBiQAFviPDBgAAQAA//8l5xJp";
const string Ech = "AEH+DQA9AAAgACABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fIAAEAAEAASAOcHVibGljLmV4YW1wbGUAAA==";
var root = Path.Combine(Path.GetTempPath(), "NothingVpn.ConfigInterop", Guid.NewGuid().ToString("N"));
var paths = new AppPaths(root, Path.Combine(root, "configs"), Path.Combine(root, "rulesets"),
    Path.Combine(root, "logs"), Path.Combine(root, "profiles.json"), Path.Combine(root, "subscriptions.json"), Path.Combine(root, "state.json"));
var xrayPath = Path.Combine(root, "xray.exe");
var options = new JsonSerializerOptions
{
    PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
    DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull
};
var cases = new List<(string Name, JsonNode Expected)>();
var input = new List<string>();

try
{
    var store = new ServiceRuleSetStore(paths.RuleSetsDir);
    foreach (var mode in new[] { ConnectionMode.Proxy, ConnectionMode.Tun, ConnectionMode.TunApps })
        foreach (var dns in new[] { DnsMode.Doh, DnsMode.System })
            foreach (var detour in new[] { DnsDetour.Direct, DnsDetour.Proxy })
                foreach (var strict in new[] { false, true })
                    foreach (var kind in new[] { "reality-sing-box", "reality-auto", "tls-ws", "grpc-none", "xhttp-default", "xhttp-link", "tls-ech" })
                    {
                        var p = new VpnProfile
                        {
                            Id = "0123456789abcdef",
                            Uuid = "11111111-2222-3333-4444-555555555555",
                            Host = "node.example",
                            Port = 443,
                            Type = "tcp",
                            Security = "reality",
                            Sni = "site.example",
                            Fingerprint = "chrome",
                            Flow = "xtls-rprx-vision",
                            RealityPublicKey = "synthetic-key",
                            RealityShortId = "a1b2",
                            Engine = OutboundEngine.Auto
                        };
                        switch (kind)
                        {
                            case "reality-sing-box": p.Engine = OutboundEngine.SingBox; break;
                            case "tls-ws": p.Type = "ws"; p.Security = "tls"; p.Alpn = ["h2", "http/1.1"]; p.WsPath = "/ws"; p.WsHost = "cdn.example"; break;
                            case "grpc-none": p.Type = "grpc"; p.Security = "none"; p.Host = "203.0.113.7"; p.GrpcServiceName = "sample"; break;
                            case "xhttp-default": p.Type = "xhttp"; p.Host = "2001:db8::7"; p.XhttpPath = "/xh"; p.XhttpMode = XhttpMode.StreamUp; break;
                            case "xhttp-link":
                                p.Type = "xhttp"; p.XhttpMode = XhttpMode.PacketUp; p.XhttpHost = "cdn.example";
                                p.XhttpExtra = new()
                                {
                                    Headers = new() { ["X-Sample"] = "test" },
                                    XPaddingBytes = "100-1000",
                                    Xmux = new() { MaxConnections = "2", HKeepAlivePeriod = -1 }
                                };
                                break;
                            case "tls-ech":
                                p.Security = "tls"; p.Type = "tcp"; p.ExtraQuery["ech"] = Ech;
                                p.Encryption = "mlkem768x25519plus.native.0rtt." + Convert.ToBase64String(Enumerable.Range(1, 32).Select(n => (byte)n).ToArray()).TrimEnd('=').Replace('+', '-').Replace('/', '_');
                                break;
                        }
                        var state = new AppStateModel
                        {
                            Mode = mode,
                            DnsMode = dns,
                            DnsDetour = detour,
                            TunStrictRoute = strict,
                            TunStack = OperatingSystem.IsWindows() ? TunStack.Default : TunStack.System, // целевой стек Windows
                            TunAppProcessPaths = [Path.Combine(root, "Apps", "browser.exe"), Path.Combine(root, "Games", "game.exe")],
                            DomainExceptions = [new() { Domain = "Пример.РФ.", IncludeSubdomains = true, Enabled = true }, new() { Domain = "exact.example", IncludeSubdomains = false, Enabled = true }],
                            UserRuleSets = [
                                new(){Tag="geoip-misleading-name",FileName="first.srs",Enabled=true,Action=RuleSetAction.Direct},
                new(){Tag="block",FileName="second.srs",Enabled=true,Action=RuleSetAction.Block},
                new(){Tag="geosite-misleading-name",FileName="third.srs",Enabled=true,Action=RuleSetAction.Direct}
                            ],
                            SingBoxLogLevel = strict ? LogLevel.Warn : LogLevel.Debug
                        };
                        if (strict) { state.TunAddressCidr = "198.18.11.1/30"; state.TunMtu = 1400; }
                        var request = EngineRequestMapper.CreateRequest(p, state);
                        request.RuleSets[0].Content = Convert.FromBase64String(DomainList);
                        request.RuleSets[1].Content = Convert.FromBase64String(DomainList);
                        request.RuleSets[2].Content = Convert.FromBase64String(IpList);
                        var engine = OutboundEnginePolicy.Resolve(p.Engine, p.Type, p.Security, p.Encryption, VlessProfileSecurity.Ech(p));
                        LocalSocksUpstream? upstream = engine == OutboundEngine.Xray ? new(41000, "test-user", "test-password", xrayPath) : null;
                        // Тот же маппинг, нормализация и имена rule-set, что в SingBoxVpnEngine.
                        var mapped = EngineRequestMapper.ToProfile(request);
                        var normalized = EngineRequestMapper.ToState(request);
                        AppStateNormalizer.Normalize(normalized, new PathPolicyPort());
                        var names = store.Prepare(request.RuleSets);
                        var ipTags = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                        for (var i = 0; i < names.Count; i++)
                        {
                            normalized.UserRuleSets[i].FileName = names[i];
                            if (dns == DnsMode.Doh && normalized.UserRuleSets[i].Action == RuleSetAction.Direct &&
                                SrsRuleSetInspector.HasIpConditions(Path.Combine(paths.RuleSetsDir, names[i])))
                                ipTags.Add(normalized.UserRuleSets[i].Tag);
                        }
                        var expected = new JsonObject
                        {
                            ["singBox"] = JsonSerializer.SerializeToNode(SingBoxConfigGenerator.Build(paths, mapped, normalized, upstream, ipTags), options),
                            ["xray"] = upstream is null ? null : JsonNode.Parse(XrayConfigGenerator.Serialize(mapped, normalized, upstream))
                        };
                        cases.Add(($"{mode}/{dns}/{detour}/{strict}/{kind}", expected));
                        input.Add(JsonSerializer.Serialize(new { request, rulesDir = paths.RuleSetsDir, xrayPath = upstream?.ProcessPath }));
                    }

    using var child = Process.Start(new ProcessStartInfo("cargo")
    {
        WorkingDirectory = Project(),
        UseShellExecute = false,
        CreateNoWindow = true,
        RedirectStandardInput = true,
        RedirectStandardOutput = true,
        RedirectStandardError = true,
        ArgumentList = { "run", "--release", "--locked", "--example", "config_interop" }
    })!;
    using var deadline = new CancellationTokenSource(TimeSpan.FromMinutes(10));
    var errors = child.StandardError.ReadToEndAsync(deadline.Token);
    var output = child.StandardOutput.ReadToEndAsync(deadline.Token);
    try
    {
        await child.StandardInput.WriteAsync(string.Join('\n', input).AsMemory(), deadline.Token);
        child.StandardInput.Close();
        await child.WaitForExitAsync(deadline.Token);
        if (child.ExitCode != 0) throw new InvalidOperationException(await errors);
        var lines = (await output).Split('\n', StringSplitOptions.RemoveEmptyEntries);
        if (lines.Length != cases.Count) throw new InvalidOperationException("Неверное число ответов.");
        for (var i = 0; i < lines.Length; i++)
        {
            if (!JsonNode.DeepEquals(cases[i].Expected, JsonNode.Parse(lines[i])))
                throw new InvalidOperationException($"Различие конфигов: {cases[i].Name}\n.NET: {cases[i].Expected}\nRust: {lines[i]}");
        }
        Console.WriteLine($"Совпали все {cases.Count} пар конфигов .NET/Rust.");
    }
    finally { if (!child.HasExited) { child.Kill(entireProcessTree: true); await child.WaitForExitAsync(); } }
}
finally { if (Directory.Exists(root)) Directory.Delete(root, recursive: true); }

static string Project([CallerFilePath] string file = "") => Path.GetDirectoryName(Path.GetDirectoryName(file))!;
