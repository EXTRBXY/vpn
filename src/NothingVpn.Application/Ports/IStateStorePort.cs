using NothingVpn.Application.Models;

namespace NothingVpn.Application.Ports;

public interface IStateStorePort
{
    /// <summary>Читает состояние без записи на диск; недостающие встроенные rule-set добавляются только в модель.</summary>
    AppStateModel Load();

    /// <summary>Прерывает синхронизацию, если прежний выбор нельзя прочитать.</summary>
    AppStateModel LoadForUpdate() => Load();

    void Save(AppStateModel state);

    /// <summary>Дописывает в файл недостающие встроенные rule-set. Возвращает true, если файл был перезаписан.</summary>
    bool SaveMissingBuiltinRuleSets();
}
