namespace NothingVpn.Domain.Subscriptions;

public static class SubscriptionSyncPolicy
{
    public const int DefaultUpdateIntervalHours = 24;
    public const int MinUpdateIntervalHours = 1;
    public const int MaxUpdateIntervalHours = 24 * 30;

    public static DateTimeOffset? NextUpdate(DateTimeOffset? lastSuccessUtc, int intervalHours)
    {
        if (lastSuccessUtc is null)
            return null;

        if (intervalHours is < MinUpdateIntervalHours or > MaxUpdateIntervalHours)
            intervalHours = DefaultUpdateIntervalHours;

        var utc = lastSuccessUtc.Value.ToUniversalTime();
        var interval = TimeSpan.FromHours(intervalHours);
        return utc > DateTimeOffset.MaxValue - interval ? DateTimeOffset.MaxValue : utc + interval;
    }

    public static bool RequiresConfirmation(int existing, int removed) => existing >= 3 && removed > existing / 2;
}
