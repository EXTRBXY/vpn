using NothingVpn.Domain.Models;

namespace NothingVpn.Domain.Subscriptions;

public static class SubscriptionUserinfoParser
{
    public static bool TryParse(string? header, out SubscriptionUserInfo info)
    {
        info = new SubscriptionUserInfo();
        if (string.IsNullOrWhiteSpace(header))
            return false;

        long? upload = null;
        long? download = null;
        long? total = null;
        long? expire = null;

        foreach (var part in header.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            var idx = part.IndexOf('=');
            if (idx <= 0)
                continue;

            var key = part[..idx].Trim();
            var value = part[(idx + 1)..].Trim();
            if (!long.TryParse(value, out var number) || number < 0)
                continue;

            if (key.Equals("upload", StringComparison.OrdinalIgnoreCase))
                upload = number;
            else if (key.Equals("download", StringComparison.OrdinalIgnoreCase))
                download = number;
            else if (key.Equals("total", StringComparison.OrdinalIgnoreCase))
                total = number;
            else if (key.Equals("expire", StringComparison.OrdinalIgnoreCase) && number <= DateTimeOffset.MaxValue.ToUnixTimeSeconds())
                expire = number;
        }

        if (upload is null && download is null && total is null && expire is null)
            return false;

        info = new SubscriptionUserInfo
        {
            Upload = upload,
            Download = download,
            Total = total,
            ExpireUtc = expire is > 0 ? DateTimeOffset.FromUnixTimeSeconds(expire.Value) : null,
            ExpirationKnown = expire.HasValue
        };
        return true;
    }
}
