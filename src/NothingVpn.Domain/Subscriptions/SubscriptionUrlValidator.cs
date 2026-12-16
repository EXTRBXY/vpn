namespace NothingVpn.Domain.Subscriptions;

public static class SubscriptionUrlValidator
{
    public static bool SameAddress(string left, string right) =>
        Uri.TryCreate(left, UriKind.Absolute, out var first) && Uri.TryCreate(right, UriKind.Absolute, out var second) &&
        Uri.Compare(first, second, UriComponents.SchemeAndServer, UriFormat.UriEscaped, StringComparison.OrdinalIgnoreCase) == 0 &&
        Uri.Compare(first, second, UriComponents.PathAndQuery | UriComponents.UserInfo, UriFormat.UriEscaped, StringComparison.Ordinal) == 0;

    public static void EnsureValid(string url)
    {
        if (string.IsNullOrWhiteSpace(url))
            throw new ArgumentException("URL подписки обязателен.", nameof(url));

        if (!Uri.TryCreate(url.Trim(), UriKind.Absolute, out var uri))
            throw new ArgumentException("Некорректный URL подписки.", nameof(url));

        if (!string.Equals(uri.Scheme, "https", StringComparison.OrdinalIgnoreCase))
            throw new ArgumentException("URL подписки должен использовать https.", nameof(url));
    }
}
