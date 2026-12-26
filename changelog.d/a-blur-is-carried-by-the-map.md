### Changed

- A shadow's and a mask filter's blur is carried by the transform it is drawn under, as the shape is: under a
  scale of the axes apart it is as much narrower along the axis that shrinks, and under a shear it leans with the
  shape. The shadow of a card squeezed by a transition no longer stands out past the card, and a shadow looks the
  same whether it is drawn under the transform or as part of a layer (ADR-0545). An elevation's shadow under a
  turned uneven scale falls towards the card's lowest side, half an elevation away.
- `DamageExtent::Bounded` holds one `Rect<f64>`, the reach of a blur in it, where it held a rect and a `spread`.

### Removed

- `DamageExtent::rect`: `DamageExtent::Bounded(rect)` says the same.
