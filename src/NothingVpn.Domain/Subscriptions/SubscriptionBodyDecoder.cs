using System.Text;

namespace NothingVpn.Domain.Subscriptions;

public static class SubscriptionBodyDecoder
{
    private static readonly UTF8Encoding StrictUtf8 = new(false, true);

    public static string DecodeBody(string raw)
    {
        if (string.IsNullOrWhiteSpace(raw))
            throw new InvalidOperationException("Пустой ответ подписки.");

        var trimmed = TrimBody(raw);
        if (LooksLikePlainText(trimmed))
            return trimmed;

        if (!TryDecodeBase64Utf8(trimmed, out var decoded) || string.IsNullOrWhiteSpace(decoded))
            throw new InvalidOperationException("Не удалось декодировать тело подписки.");

        return TrimBody(decoded);
    }

    private static string TrimBody(string text) => text.Trim().TrimStart('\ufeff').Trim();

    private static bool LooksLikePlainText(string text) => text.Contains("://", StringComparison.Ordinal) ||
        text.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Any(line => SubscriptionLinkExtractor.IsComment(line) ||
                         "vless".StartsWith(line, StringComparison.OrdinalIgnoreCase) ||
                         line.StartsWith("vless", StringComparison.OrdinalIgnoreCase));

    private static bool TryDecodeBase64Utf8(string input, out string decoded)
    {
        decoded = string.Empty;
        try
        {
            decoded = StrictUtf8.GetString(Convert.FromBase64String(input));
            return true;
        }
        catch (Exception ex) when (ex is FormatException or DecoderFallbackException)
        {
            return false;
        }
    }
}
