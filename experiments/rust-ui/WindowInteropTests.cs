using System.Diagnostics;
using System.Runtime.CompilerServices;
using NothingVpn.Desktop.Wpf;

namespace NothingVpn.Application.Tests;

public sealed class WindowInteropTests
{
    private static Process Rust(Guid id, string role, [CallerFilePath] string file = "")
    {
        var start = new ProcessStartInfo("cargo")
        {
            WorkingDirectory = Path.GetDirectoryName(file)!,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            ArgumentList = { "run", "--release", "--locked", "--example", "window_interop", "--", id.ToString(), role }
        };
        return Process.Start(start)!;
    }

    private static readonly string[] Args = ["--start", "--mode=tun_apps", "--profile", "Тест 🌊", ""];

    [Fact]
    public async Task RustWindow_AcceptsWpfArguments()
    {
        var id = Guid.NewGuid();
        using var child = Rust(id, "primary");
        Assert.Equal("ready", await child.StandardOutput.ReadLineAsync());
        using var primary = SingleInstance.Acquire($"NothingVpn.WindowInterop.{id}", Args);
        Assert.Null(primary);
        await child.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(15));
        Assert.Equal(0, child.ExitCode);
    }

    [Fact]
    public void RustWindow_ForwardsToWpf()
    {
        // Мьютекс WPF должен освобождаться на том же потоке.
        var id = Guid.NewGuid();
        using var primary = SingleInstance.Acquire($"NothingVpn.WindowInterop.{id}", []);
        Assert.NotNull(primary);
        using var received = new System.Collections.Concurrent.BlockingCollection<string[]>();
        primary.StartServer(received.Add);
        using var child = Rust(id, "secondary");
        Assert.True(child.WaitForExit(600_000));
        Assert.Equal(0, child.ExitCode);
        Assert.True(received.TryTake(out var actual, TimeSpan.FromSeconds(3)));
        Assert.Equal(Args, actual);
        Assert.Empty(received);
    }
}
