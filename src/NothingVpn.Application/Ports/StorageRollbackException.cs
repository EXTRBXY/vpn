namespace NothingVpn.Application.Ports;

public sealed class StorageRollbackException(Exception commitError, Exception rollbackError)
    : IOException("Не удалось восстановить данные подписок после ошибки сохранения.", new AggregateException(commitError, rollbackError))
{
}
