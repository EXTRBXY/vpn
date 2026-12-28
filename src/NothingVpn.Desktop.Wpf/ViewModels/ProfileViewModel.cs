using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Windows.Input;
using NothingVpn.Application.Models;
using NothingVpn.Domain.Models;
using NothingVpn.Presentation;

namespace NothingVpn.Desktop.Wpf;

public sealed class ProfileViewModel : INotifyPropertyChanged
{
    private readonly IProfileManagementController _controller;
    private readonly RelayCommand _editCommand;
    private readonly RelayCommand _deleteCommand;
    private ProfileListItem? _selectedProfile;
    private bool _loaded;

    public ProfileViewModel(IProfileManagementController controller, SubscriptionViewModel subscriptionManager)
    {
        _controller = controller;
        SubscriptionManager = subscriptionManager;
        SubscriptionManager.ProfilesChanged += (_, _) =>
        {
            if (_loaded) Reload();
            ProfilesChanged?.Invoke(this, null);
        };
        AddCommand = new RelayCommand(() => EditRequested?.Invoke(this, null));
        _editCommand = new RelayCommand(RequestEdit, () => SelectedProfile is not null);
        _deleteCommand = new RelayCommand(() => DeleteRequested?.Invoke(this, SelectedProfile?.Profile), () => SelectedProfile is not null);
        EditCommand = _editCommand;
        DeleteCommand = _deleteCommand;
    }

    internal void EnsureLoaded(string? activeId)
    {
        if (!_loaded) Reload(activeId);
    }

    public event PropertyChangedEventHandler? PropertyChanged;
    public event EventHandler<VpnProfile?>? EditRequested;
    public event EventHandler<VpnProfile?>? DeleteRequested;
    public event EventHandler<string?>? ProfilesChanged;

    public ObservableCollection<ProfileListItem> Profiles { get; } = [];
    public SubscriptionViewModel SubscriptionManager { get; }
    public ICommand AddCommand { get; }
    public ICommand EditCommand { get; }
    public ICommand DeleteCommand { get; }

    public ProfileListItem? SelectedProfile
    {
        get => _selectedProfile;
        set
        {
            if (ReferenceEquals(_selectedProfile, value)) return;
            _selectedProfile = value;
            OnPropertyChanged();
            OnPropertyChanged(nameof(HasSelection));
            _editCommand.RaiseCanExecuteChanged();
            _deleteCommand.RaiseCanExecuteChanged();
        }
    }

    public bool HasSelection => SelectedProfile is not null;

    public void Reload(string? preferredId = null)
    {
        var snapshot = _controller.Load();
        var selectionId = preferredId ?? SelectedProfile?.Profile.Id ?? snapshot.ActiveProfileId;
        var sources = SubscriptionManager.LoadProfileSources();
        Profiles.Clear();
        foreach (var profile in snapshot.Profiles)
        {
            var sourceIds = sources.GetValueOrDefault(profile.Id) ?? [profile.SubscriptionId];
            Profiles.Add(new ProfileListItem(profile, SubscriptionManager.DescribeSources(sourceIds)));
        }
        SelectedProfile = Profiles.FirstOrDefault(x =>
            string.Equals(x.Profile.Id, selectionId, StringComparison.OrdinalIgnoreCase));
        _loaded = true;
    }

    public VpnProfile Save(VpnProfile? existing, string link, string? name, OutboundEngine engine)
    {
        var saved = existing is null
            ? _controller.Add(link, name, engine)
            : _controller.Edit(existing.Id, link, name, engine);
        Reload(saved.Id);
        ProfilesChanged?.Invoke(this, saved.Id);
        return saved;
    }

    public void DeleteSelected()
    {
        if (SelectedProfile is null) return;
        Delete(SelectedProfile.Profile.Id, SelectedProfile.Profile.SubscriptionId);
    }

    public void Delete(string profileId, string? subscriptionId = null)
    {
        var snapshot = _controller.Delete(profileId, subscriptionId);
        Reload(snapshot.ActiveProfileId);
        // Let the home screen resolve the current persisted selection; the profile
        // manager's initial selection may predate a user change on the home screen.
        ProfilesChanged?.Invoke(this, null);
    }

    public bool TryParse(string link, out VpnProfile profile) => _controller.TryParse(link, out profile);

    private void RequestEdit()
    {
        if (SelectedProfile is not null)
            EditRequested?.Invoke(this, SelectedProfile.Profile);
    }

    private void OnPropertyChanged([CallerMemberName] string? name = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));

    public sealed record ProfileListItem(VpnProfile Profile, string Sources);
}
