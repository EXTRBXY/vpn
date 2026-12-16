using NothingVpn.Application.Models;
using NothingVpn.Domain.Subscriptions;

namespace NothingVpn.Desktop.Wpf;

public sealed class SubscriptionItemViewModel(SubscriptionModel model, int nodeCount)
{
    public SubscriptionModel Model { get; } = model;
    public string Name => Model.Name;
    public string Nodes => $"Узлы: {nodeCount}";
    public string State => Error is not null ? "Ошибка обновления" : Model.LastSyncUtc is null ? "Не обновлялась" : "Список обновлён";
    public string? Error => SubscriptionErrorMessages.ForDisplay(Model.LastError);
    public string LastSync => Model.LastSyncUtc is { } sync ? $"Последнее: {FormatDateTime(sync)}" : "Последнее: —";
    public string NextSync => Model.Enabled
        ? SubscriptionSyncPolicy.NextUpdate(Model.LastSyncUtc, Model.UpdateIntervalHours) is { } next && next > DateTimeOffset.UtcNow
            ? $"Следующее: {FormatDateTime(next)}"
            : "В ближайшем цикле"
        : "Автообновление выключено";
    public string LoadingRoute => Model.UseSystemProxy ? "Системный прокси" : "Прямая загрузка";
    public string Used => UsedBytes is { } used ? $"Использовано: {FormatBytes(used)}" : "Использовано: —";
    public string Remaining => Model.UserInfo.Total switch
    {
        0 => "Без лимита трафика",
        > 0 when UsedBytes is { } used && used >= Model.UserInfo.Total.Value => $"Лимит исчерпан ({FormatBytes(Model.UserInfo.Total.Value)})",
        > 0 when UsedBytes is { } used => $"Осталось: {FormatBytes(Model.UserInfo.Total.Value - used)} из {FormatBytes(Model.UserInfo.Total.Value)}",
        > 0 => $"Лимит: {FormatBytes(Model.UserInfo.Total.Value)}",
        _ => "Осталось: —"
    };
    public string Expires => Model.UserInfo.ExpireUtc is { } expires
        ? expires <= DateTimeOffset.UtcNow ? $"Истекла {expires.ToLocalTime():dd.MM.yyyy}" : $"До {expires.ToLocalTime():dd.MM.yyyy}"
        : Model.UserInfo.ExpirationKnown ? "Без срока" : "Срок неизвестен";

    private decimal? UsedBytes => Model.UserInfo.Upload is >= 0 and { } upload && Model.UserInfo.Download is >= 0 and { } download
        ? (decimal)upload + download : null;

    private static string FormatDateTime(DateTimeOffset value) => value.ToLocalTime().ToString("dd.MM.yyyy HH:mm");

    private static string FormatBytes(decimal bytes)
    {
        string[] units = ["Б", "КБ", "МБ", "ГБ", "ТБ", "ПБ", "ЭБ"];
        var value = bytes;
        var unit = 0;
        while (value >= 1024 && unit < units.Length - 1) { value /= 1024; unit++; }
        return unit == 0 ? $"{value:0} {units[unit]}" : $"{value:0.##} {units[unit]}";
    }
}
