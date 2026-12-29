using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Security.Cryptography;
using System.Text.Json;
using NothingVpn.Application.Models;
using NothingVpn.Application.Engine;
using NothingVpn.Infrastructure.ServiceChannel;
using NothingVpn.Application.Services;
using NothingVpn.Infrastructure.Ports;
using NothingVpn.Infrastructure.Profile;

namespace NothingVpn.Application.Tests;

public sealed partial class StorageRoundtripTests
{
    [Fact]
    public async Task RustStorage_ExchangesEncryptedFilesWithDotNet()
    {
        var paths = new FakeAppPathsPort(Path.Combine(_root, "NothingVpn.Tray"));
        var settings = new StateStorePort(paths);
        var profiles = new ProfileStorePort(paths);
        var subscriptions = new SubscriptionStorePort(paths);
        var subscription = FilledSubscription();
        subscriptions.Upsert(subscription);
        var state = FilledState();
        state.UpdateLastCheckUtc = state.UpdateLastCheckUtc!.Value.AddTicks(1234567);
        state.DomainExceptions.Add(new() { Domain = "Пример.РФ." });
        settings.Save(state);
        var rules = Path.Combine(_root, "NothingVpn.Tray", "rulesets");
        Directory.CreateDirectory(rules);
        foreach (var r in state.UserRuleSets.Where(r => r.Enabled))
            File.WriteAllBytes(Path.Combine(rules, r.FileName), System.Text.Encoding.UTF8.GetBytes(r.Tag));

        const string prefix = "vless://11111111-1111-1111-1111-111111111111@node.example:443?security=tls&type=";
        const string extra = """
            {"headers":{"X-Z":"озеро 🌊 + <слово> & ' \" / \\","X-A":"last"},"xPaddingBytes":123,"xmux":{"maxConcurrency":3}}
            """;
        var encryption = "mlkem768x25519plus.native.0rtt." +
            Convert.ToBase64String(Enumerable.Range(1, 32).Select(i => (byte)i).ToArray()).TrimEnd('=').Replace('+', '-').Replace('/', '_');
        VpnProfile[] expected =
        [
            FilledProfile(),
            VlessLinkParser.Parse(prefix + "tcp"),
            VlessLinkParser.Parse(prefix + "ws&path=%2Fa&host=ws.example"),
            VlessLinkParser.Parse(prefix + "grpc&serviceName=test"),
            VlessLinkParser.Parse(prefix + "xhttp&mode=packet-up&path=%2Fb&extra=" + Uri.EscapeDataString(extra)),
            VlessLinkParser.Parse(prefix + "xhttp&encryption=" + encryption),
            VlessLinkParser.Parse("vless://11111111-1111-1111-1111-111111111111@[2001:db8::1]:443?type=tcp&security=reality&sni=site.example&pbk=sample&sid=aa#Test")
        ];
        foreach (var profile in expected)
            profiles.Upsert(profile);

        var start = new ProcessStartInfo("cargo")
        {
            WorkingDirectory = StorageProject(),
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardError = true
        };
        start.Environment["LOCALAPPDATA"] = _root;
        foreach (var arg in new[] { "run", "--release", "--locked", "--example", "interop", "--", Path.GetFileName(_root) })
            start.ArgumentList.Add(arg);
        using var child = Process.Start(start)!;
        var errors = child.StandardError.ReadToEndAsync();
        await child.WaitForExitAsync();
        Assert.True(child.ExitCode == 0, await errors);

        // Читаем именно основной файл. Откат на .bak не должен скрыть ошибку совместимости.
        var files = paths.Get();
        var original = Assert.Single(ReadPrimary<NothingVpn.Infrastructure.Store.SubscriptionRecord[]>(files.SubscriptionsJsonPath + ".bak"));
        Assert.Equal(subscription.Name, original.Name);
        subscription.Name = "Подписка из Rust";
        Assert.Equal(Serialize(subscription), Serialize(Assert.Single(subscriptions.Load())));
        Assert.Equal(Serialize(state), Serialize(ReadPrimary<AppStateModel>(files.StateJsonPath + ".bak")));
        Assert.Equal(Serialize(expected), Serialize(ReadPrimary<VpnProfile[]>(files.ProfilesJsonPath + ".bak")));
        expected[0].Name = "Из Rust";
        state.DebugLogs = false;
        AppStateNormalizer.Normalize(state, new PathPolicyPort());
        await using var frames = File.OpenRead(Path.Combine(_root, "frames.bin"));
        for (var i = 0; i < expected.Length; i++)
        {
            var message = await ServiceFrameCodec.ReadAsync(frames, TimeSpan.FromSeconds(3), default);
            Assert.NotNull(message);
            Assert.Equal(EngineContract.Version, message.ContractVersion);
            Assert.Equal(ServiceMessageTypes.Connect, message.Type);
            Assert.Equal(i + 1L, message.Id);
            var request = EngineRequestMapper.CreateRequest(expected[i], state);
            foreach (var rule in request.RuleSets)
                rule.Content = System.Text.Encoding.UTF8.GetBytes(rule.Tag);
            Assert.Equal(Serialize(request), Serialize(message.Request!));
        }
        var stop = await ServiceFrameCodec.ReadAsync(frames, TimeSpan.FromSeconds(3), default);
        Assert.Equal(ServiceMessageTypes.Disconnect, stop!.Type);
        Assert.Null(stop.Request);
        Assert.Equal(frames.Length, frames.Position);
        Assert.Equal(Serialize(state), Serialize(ReadPrimary<AppStateModel>(files.StateJsonPath)));
        Assert.Equal(Serialize(expected), Serialize(ReadPrimary<VpnProfile[]>(files.ProfilesJsonPath)));
        Assert.Equal(Serialize(state), Serialize(settings.Load()));
        Assert.Equal(Serialize(expected), Serialize(profiles.Load()));
    }

    private static string StorageProject([CallerFilePath] string file = "") => Path.GetDirectoryName(file)!;

    private static T ReadPrimary<T>(string path)
    {
        var bytes = File.ReadAllBytes(path);
        Assert.True(bytes.AsSpan().StartsWith("NV1"u8));
        var json = ProtectedData.Unprotect(bytes[3..], null, DataProtectionScope.CurrentUser);
        return JsonSerializer.Deserialize<T>(json, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase })!;
    }
}
