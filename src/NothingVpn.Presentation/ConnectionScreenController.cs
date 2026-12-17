using NothingVpn.Application.Models;
using NothingVpn.Application.Services;
using NothingVpn.Domain.Models;
using NothingVpn.Domain.Policies;

namespace NothingVpn.Presentation;

public sealed class ConnectionScreenController : IConnectionScreenController
{
    private readonly IProfileService _profileService;
    private readonly ISettingsService _settingsService;

    public ConnectionScreenController(
        IProfileService profileService,
        ISettingsService settingsService)
    {
        _profileService = profileService;
        _settingsService = settingsService;
    }

    public ConnectionScreenSnapshot Load()
    {
        var profiles = _profileService.GetProfiles();
        var state = _settingsService.GetState();
        NormalizeCollections(state);
        var normalizedDetour = DnsDetourPolicy.EffectiveDetour(state.Mode, state.DnsDetour);
        var detourChanged = state.DnsDetour != normalizedDetour;
        state.DnsDetour = normalizedDetour;

        var activeId = state.ActiveProfileId;
        var previousId = state.DisconnectedProfileId;
        var required = state.ProfileSelectionRequired;
        var selected = required ? null : profiles.FirstOrDefault(p =>
            string.Equals(p.Id, activeId ?? previousId, StringComparison.OrdinalIgnoreCase));
        var requireSelection = required || (selected is null && previousId is not null);
        if (!requireSelection)
            selected ??= profiles.FirstOrDefault();
        var selectedId = requireSelection ? null : selected?.Id ?? string.Empty;
        var selectionChanged = previousId is not null ||
            !string.Equals(activeId ?? string.Empty, selectedId ?? string.Empty, StringComparison.OrdinalIgnoreCase);

        if (detourChanged || selectionChanged)
        {
            // DnsDetour приводит к допустимому значению сама запись (AppStateNormalizer).
            _settingsService.UpdateState(current =>
            {
                if (selectionChanged && current.ProfileSelectionRequired == required &&
                    current.ActiveProfileId == activeId && current.DisconnectedProfileId == previousId)
                    SetSelection(current, selectedId, requireSelection);
                state = current;
            });
            if (selectionChanged)
                selected = state.ProfileSelectionRequired ? null : profiles.FirstOrDefault(p =>
                    string.Equals(p.Id, state.ActiveProfileId, StringComparison.OrdinalIgnoreCase));
        }

        return new ConnectionScreenSnapshot(state, profiles, selected);
    }

    public void SelectMode(AppStateModel state, ConnectionMode mode)
    {
        var normalized = ConnectionPolicy.Modes.Normalize(mode);
        _settingsService.UpdateState(current => current.Mode = normalized);
        state.Mode = normalized;
        state.DnsDetour = DnsDetourPolicy.EffectiveDetour(normalized, state.DnsDetour);
    }

    public void SelectProfile(AppStateModel state, string? profileId)
    {
        var normalized = profileId?.Trim() ?? string.Empty;
        _settingsService.UpdateState(current => SetSelection(current, normalized,
            normalized.Length == 0 && current.ProfileSelectionRequired));
        SetSelection(state, normalized, normalized.Length == 0 && state.ProfileSelectionRequired);
    }

    private static void SetSelection(AppStateModel state, string? id, bool required)
    {
        state.ActiveProfileId = id;
        state.DisconnectedProfileId = null;
        state.ProfileSelectionRequired = required;
    }

    private static void NormalizeCollections(AppStateModel state)
    {
        state.TunAppProcessPaths ??= new List<string>();
        state.UserRuleSets ??= new List<UserRuleSetModel>();
    }
}
