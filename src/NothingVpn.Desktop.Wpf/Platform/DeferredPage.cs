using System.Windows;
using System.Windows.Controls;
using Size = System.Windows.Size;

namespace NothingVpn.Desktop.Wpf;

/// <summary>Свёрнутую страницу WPF не измеряет. После первого показа сохраняем дерево и позицию прокрутки.</summary>
public sealed class DeferredPage : Decorator
{
    public DataTemplate PageTemplate { get; set; } = null!;

    protected override Size MeasureOverride(Size constraint)
    {
        Child ??= (UIElement)PageTemplate.LoadContent();
        return base.MeasureOverride(constraint);
    }
}
