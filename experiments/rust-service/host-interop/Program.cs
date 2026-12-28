// Только Windows CI: настоящий клиент WPF без запуска VPN, профилей или WinINET.
using NothingVpn.Application.Ports;
using NothingVpn.Domain.Models;
using NothingVpn.Infrastructure.ServiceChannel;

using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(30));
for (int i = 0; i < 2; i++)
{
    using var engine = new PipeVpnEngine(new TestLog(), Path.GetTempPath());
    var status = await engine.RefreshStatusAsync(timeout.Token);
    if (status.IsRunning) throw new InvalidOperationException("Smoke не должен запускать VPN.");
    await engine.DisconnectAsync(timeout.Token);
    status = await engine.RefreshStatusAsync(timeout.Token);
    if (status.IsRunning) throw new InvalidOperationException("Служба не остановлена.");
}
Console.WriteLine("WPF PipeVpnEngine: authenticated SCM pipe, subscribe, status, disconnect and reconnect OK");

sealed class TestLog : ILogPort
{
    private int _version;
    public int Version => Volatile.Read(ref _version);
    public string SnapshotText(LogLevel minLevel) => "";
    public string? TryGetLatestMessage(LogLevel minLevel) => null;
    public void Append(LogLevel level, string source, string message) => Interlocked.Increment(ref _version);
    public void Clear() => Interlocked.Increment(ref _version);
}
