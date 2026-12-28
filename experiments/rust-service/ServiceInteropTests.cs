using System.Diagnostics;
using System.Runtime.CompilerServices;
using NothingVpn.Application.Engine;
using NothingVpn.Application.Models;
using NothingVpn.Domain.Models;
using NothingVpn.Infrastructure.Profile;
using NothingVpn.Infrastructure.ServiceChannel;

namespace NothingVpn.Application.Tests;

public sealed class ServiceInteropTests
{
    [Fact]
    public async Task RustService_AcceptsDotNetCommandsAndReturnsV5Status()
    {
        const string prefix = "vless://11111111-1111-1111-1111-111111111111@node.example:443?security=tls&type=";
        const string extra = """{"headers":{"X-Test":"озеро"},"xmux":{"maxConcurrency":3}}""";
        var profile = VlessLinkParser.Parse(prefix + "xhttp&mode=packet-up&extra=" + Uri.EscapeDataString(extra));
        var modes = new[] { ConnectionMode.Proxy, ConnectionMode.Tun, ConnectionMode.TunApps };
        using var frames = new MemoryStream();
        long id = 0;
        foreach (var mode in modes)
        {
            var state = new AppStateModel
            {
                Mode = mode,
                TunAppProcessPaths = [@"C:\Test\Программа.exe"],
                DomainExceptions = [new() { Domain = "Пример.РФ." }]
            };
            var request = EngineRequestMapper.CreateRequest(profile, state);
            request.RuleSets.Add(new() { Tag = "sample", FileName = "sample.srs", Content = [0, 251, 255] });
            frames.Write(ServiceFrameCodec.Encode(new() { Id = ++id, Type = ServiceMessageTypes.Connect, Request = request }));
        }
        frames.Write(ServiceFrameCodec.Encode(new() { Id = ++id, Type = ServiceMessageTypes.Disconnect }));
        var bad = EngineRequestMapper.CreateRequest(profile, new AppStateModel());
        bad.Profile.Uuid = "invalid";
        frames.Write(ServiceFrameCodec.Encode(new() { Id = ++id, Type = ServiceMessageTypes.Connect, Request = bad }));

        using var child = Process.Start(new ProcessStartInfo("cargo")
        {
            WorkingDirectory = Project(),
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            ArgumentList = { "run", "--release", "--locked", "--example", "service_interop" }
        })!;
        using var deadline = new CancellationTokenSource(TimeSpan.FromMinutes(10));
        var errors = child.StandardError.ReadToEndAsync(deadline.Token);
        var input = child.StandardInput.BaseStream;
        await input.WriteAsync(frames.ToArray(), deadline.Token);
        child.StandardInput.Close();
        var output = child.StandardOutput.BaseStream;
        await using var replies = new MemoryStream();
        await output.CopyToAsync(replies, deadline.Token);
        await child.WaitForExitAsync(deadline.Token);
        Assert.True(child.ExitCode == 0, await errors);
        replies.Position = 0;
        for (int i = 0; i < id; i++)
        {
            var reply = await ServiceFrameCodec.ReadAsync(replies, TimeSpan.FromSeconds(3), deadline.Token);
            Assert.NotNull(reply);
            Assert.Equal(EngineContract.Version, reply.ContractVersion);
            Assert.Equal(i + 1L, reply.Id);
            if (i == modes.Length + 1)
            {
                Assert.Equal(ServiceMessageTypes.Error, reply.Type);
                Assert.Equal(ServiceErrorCodes.Failed, reply.Error!.Code);
                Assert.Null(reply.Status);
                continue;
            }
            Assert.Equal(ServiceMessageTypes.Result, reply.Type);
            Assert.Equal(i < modes.Length, reply.Status!.IsRunning);
            if (i < modes.Length)
            {
                Assert.Equal(modes[i], reply.Status.Mode);
                Assert.Equal(profile.Id, reply.Status.ProfileId);
            }
        }
        Assert.Equal(replies.Length, replies.Position);
    }

    private static string Project([CallerFilePath] string file = "") => Path.GetDirectoryName(file)!;
}
