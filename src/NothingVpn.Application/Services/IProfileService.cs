using NothingVpn.Application.Models;
using NothingVpn.Domain.Models;

namespace NothingVpn.Application.Services;

public interface IProfileService
{
    IReadOnlyList<VpnProfile> GetProfiles();
    IReadOnlyList<VpnProfile> ImportFromVlessLink(string link);
    IReadOnlyList<VpnProfile> DeleteProfile(string profileId);

    bool TryParseVlessLink(string link, out VpnProfile profile);

    /// <summary>Тот же разбор, что <see cref="TryParseVlessLink"/>, с текстом ошибки парсера и без записи профиля.</summary>
    VpnProfile ParseVlessLink(string link);

    /// <param name="engine">Выбор движка пользователем; несовместимый с транспортом отклоняется.</param>
    VpnProfile UpsertFromVlessLink(string link, string? nameOverride, OutboundEngine engine);
}
