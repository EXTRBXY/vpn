namespace NothingVpn.Application.Models;

public sealed class SubscriptionFetchResult
{
    public bool Success { get; init; }
    public int? StatusCode { get; init; }
    public string Body { get; init; } = string.Empty;
    public IReadOnlyDictionary<string, string> Headers { get; init; }
        = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
    public SubscriptionFetchFailure Failure { get; init; }

    public string? Error => Success ? null : Failure switch
    {
        SubscriptionFetchFailure.Incomplete => SubscriptionErrorMessages.Incomplete,
        SubscriptionFetchFailure.TooLarge => SubscriptionErrorMessages.TooLarge,
        SubscriptionFetchFailure.InvalidEncoding => SubscriptionErrorMessages.InvalidEncoding,
        SubscriptionFetchFailure.Timeout => SubscriptionErrorMessages.Timeout,
        _ => SubscriptionErrorMessages.HttpStatus(StatusCode)
    };
}

public enum SubscriptionFetchFailure { Transport, Incomplete, TooLarge, InvalidEncoding, Timeout }
