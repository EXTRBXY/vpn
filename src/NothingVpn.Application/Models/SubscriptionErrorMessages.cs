namespace NothingVpn.Application.Models;

public static class SubscriptionErrorMessages
{
    public const string NotFound = "Подписка не найдена.";
    public const string Superseded = "Подписка изменилась или началось новое обновление.";
    public const string Incomplete = "Сервер вернул неполный ответ подписки.";
    public const string TooLarge = "Размер подписки превышает допустимые 4 МиБ.";
    public const string InvalidEncoding = "Не удалось прочитать кодировку ответа подписки.";
    public const string Timeout = "Сервер подписки не ответил вовремя.";
    public const string Transport = "Не удалось загрузить подписку. Проверьте соединение и настройки загрузки.";
    public const string InvalidBody = "Пустой ответ подписки или неверный формат данных.";
    public const string MalformedLinks = "В ответе есть повреждённые или неподдерживаемые ссылки VLESS.";
    public const string NoProfiles = "В подписке нет поддерживаемых VLESS-ссылок.";
    public const string NotConfirmed = "Список узлов резко сократился, и повторная загрузка не подтвердила новый состав.";
    public const string SaveFailed = "Не удалось сохранить данные подписки.";
    public const string RollbackFailed = "Не удалось восстановить данные подписок после ошибки сохранения.";
    public const string ErrorNotSaved = "Причину ошибки также не удалось сохранить.";
    private const string HttpPrefix = "Сервер подписки вернул HTTP ";

    public static string HttpStatus(int? status) => status is >= 100 and <= 599 ? $"{HttpPrefix}{status}." : Transport;

    public static string? ForDisplay(string? error)
    {
        if (string.IsNullOrWhiteSpace(error))
            return null;

        if (error is Incomplete or TooLarge or InvalidEncoding or Timeout or Transport or InvalidBody or MalformedLinks or
            NoProfiles or NotConfirmed or SaveFailed or RollbackFailed)
            return error;

        if (error.StartsWith(HttpPrefix, StringComparison.Ordinal) && error.EndsWith('.') &&
            int.TryParse(error[HttpPrefix.Length..^1], out var code))
            return HttpStatus(code);

        return "Предыдущее обновление завершилось ошибкой.";
    }
}
